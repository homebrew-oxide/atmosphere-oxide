// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The report about a crash.

use ams_common::FatalErrorContext;
use ams_results::Error;
use ams_svc::MemoryState;
use nx_sys::context::ThreadExceptionDump;

use crate::memory::Memory;

/// The syndrome of `brk #1`, which a panic is in a release.
const PANIC_SYNDROME: u32 = 0xF200_0001;

/// Fills in what the exception and the memory of the program tell about the crash.
fn describe(report: &mut FatalErrorContext, dump: &ThreadExceptionDump, memory: &impl Memory) {
    report.magic = FatalErrorContext::MAGIC;
    report.registers = dump.cpu_gprs.map(|register| register.x());
    report.fp = dump.fp.x();
    report.lr = dump.lr.x();
    report.sp = dump.sp.x();
    report.pc = dump.pc.x();
    report.pstate = dump.pstate;
    report.esr = dump.esr;
    report.far = dump.far.x();
    if dump.esr == PANIC_SYNDROME {
        // The same report as for a panic that runs the handler.
        report.registers[0] = ams_os::abort_result().map_or(0, Error::raw).into();
        report.error_desc = FatalErrorContext::STD_ABORT_ERROR_DESC;
    } else {
        report.error_desc = refine_error(report, dump.error_desc, memory);
    }

    let trace = return_addresses(memory, report.fp);
    for (entry, address) in report.stack_trace.iter_mut().zip(trace) {
        *entry = address;
        report.stack_trace_size += 1;
    }
    report.stack_dump_size = memory.read(report.sp, &mut report.stack_dump) as u64;
}

/// Follows the chain of frames on a stack. A damaged one can be endless.
fn return_addresses(memory: &impl Memory, mut frame: u64) -> impl Iterator<Item = u64> {
    core::iter::from_fn(move || {
        if frame == 0 || !frame.is_multiple_of(16) {
            return None;
        }
        let [next, return_address] = memory.read_u64s(frame)?;
        frame = next;
        Some(return_address)
    })
}

/// Tells aborts and stack overflows from other accesses to bad addresses.
fn refine_error(report: &FatalErrorContext, error: u32, memory: &impl Memory) -> u32 {
    if error != FatalErrorContext::DATA_ABORT_ERROR_DESC {
        return error;
    }
    if report.registers[27] == FatalErrorContext::STD_ABORT_MAGIC_ADDRESS as u64
        && report.registers[28] == FatalErrorContext::STD_ABORT_MAGIC_VALUE
    {
        return FatalErrorContext::STD_ABORT_ERROR_DESC;
    }
    let state = |address| memory.query(address).map(|info| info.state);
    if state(report.sp) == Some(MemoryState::FREE)
        && state(report.sp.wrapping_add(0x1000)) == Some(MemoryState::STACK)
    {
        return FatalErrorContext::STACK_OVERFLOW_ERROR_DESC;
    }
    error
}

/// Reports an exception. The startup code installs it as the handler for all of them.
#[cfg(target_os = "horizon")]
#[doc(alias = "CrashHandler")]
pub extern "C" fn handle_exception<M: crate::SystemModule>(dump: &mut ThreadExceptionDump) {
    use core::sync::atomic::Ordering::Relaxed;

    use ams_svc::{Handle, InfoType};
    use ams_svc_user::{info, with_thread_local_region};
    use bytemuck::Zeroable;

    use crate::exosphere::api_version;
    use crate::memory::OwnMemory;

    let mut report = FatalErrorContext::zeroed();
    describe(&mut report, dump, &OwnMemory);
    if report.error_desc == FatalErrorContext::STD_ABORT_ERROR_DESC {
        crate::panic::allow_preemption();
    }
    report.program_id = info(InfoType::PROGRAM_ID, Handle::CURRENT_PROCESS, 0).unwrap_or(0);
    report.afsr0 = api_version(ams_common::RELEASE_VERSION);
    report.afsr1 = ams_os::target_firmware().raw();
    report.report_identifier = ams_svc_user::system_tick() as u64;
    let code = handle_exception::<M> as *const ();
    report.module_base = OwnMemory
        .query(code.addr() as u64)
        .map_or(0, |info| info.base_address);
    with_thread_local_region(|region| {
        let words = region.message_buffer.iter();
        for (bytes, word) in report.tls.as_chunks_mut().0.iter_mut().zip(words) {
            *bytes = word.load(Relaxed).to_ne_bytes();
        }
    });
    M::handle_fatal_error(&report)
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec;

    use ams_svc::MemoryPermission;
    use bytemuck::Zeroable;
    use nx_sys::context::CpuRegister;

    use super::*;
    use crate::memory::testing::FakeMemory;

    const STACK: u64 = 0x10_0000;

    fn stack() -> FakeMemory {
        let mut memory = FakeMemory::default();
        memory.add(
            STACK,
            MemoryState::STACK,
            MemoryPermission::READ_WRITE,
            vec![0; 0x2000],
        );
        memory
    }

    fn report(dump: &ThreadExceptionDump, memory: &FakeMemory) -> FatalErrorContext {
        let mut report = FatalErrorContext::zeroed();
        describe(&mut report, dump, memory);
        report
    }

    #[test]
    fn copies_the_registers() {
        let mut dump = ThreadExceptionDump {
            error_desc: 0x104,
            lr: CpuRegister(1),
            pc: CpuRegister(2),
            pstate: 3,
            esr: 4,
            far: CpuRegister(5),
            ..Default::default()
        };
        dump.cpu_gprs[7] = CpuRegister(77);
        let report = report(&dump, &FakeMemory::default());
        assert!(report.is_valid());
        assert_eq!(report.error_desc, 0x104);
        assert_eq!(report.registers[7], 77);
        assert_eq!((report.lr, report.pc, report.far), (1, 2, 5));
        assert_eq!((report.pstate, report.esr), (3, 4));
        assert_eq!((report.stack_trace_size, report.stack_dump_size), (0, 0));
    }

    #[test]
    fn follows_the_frames() {
        let mut memory = stack();
        memory.write_u64s(STACK + 0x100, &[STACK + 0x140, 0xAAA0]);
        memory.write_u64s(STACK + 0x140, &[STACK + 0x208, 0xBBB0]);
        let dump = ThreadExceptionDump {
            fp: CpuRegister(STACK + 0x100),
            sp: CpuRegister(STACK + 0x1F80),
            ..Default::default()
        };
        let report = report(&dump, &memory);
        // The third frame is not aligned.
        assert_eq!(report.stack_trace_size, 2);
        assert_eq!(report.stack_trace[..3], [0xAAA0, 0xBBB0, 0]);
        // The stack ends before the dump is full.
        assert_eq!(report.stack_dump_size, 0x80);
    }

    #[test]
    fn stops_after_the_longest_trace() {
        let mut memory = stack();
        memory.write_u64s(STACK + 0x100, &[STACK + 0x100, 0xAAA0]);
        let dump = ThreadExceptionDump {
            fp: CpuRegister(STACK + 0x100),
            sp: CpuRegister(STACK),
            ..Default::default()
        };
        let report = report(&dump, &memory);
        assert_eq!(
            report.stack_trace,
            [0xAAA0; FatalErrorContext::MAX_STACK_TRACE]
        );
        assert_eq!(report.stack_trace_size, 0x20);
        assert_eq!(report.stack_dump_size, 0x100);
    }

    #[test]
    fn frames_must_be_readable_as_a_whole() {
        let memory = stack();
        for fp in [STACK - 0x10, STACK + 0x2000] {
            let dump = ThreadExceptionDump {
                fp: CpuRegister(fp),
                ..Default::default()
            };
            assert_eq!(report(&dump, &memory).stack_trace_size, 0);
        }
    }

    #[test]
    fn recognizes_aborts() {
        let mut dump = ThreadExceptionDump {
            error_desc: FatalErrorContext::DATA_ABORT_ERROR_DESC,
            sp: CpuRegister(STACK),
            ..Default::default()
        };
        dump.cpu_gprs[28] = CpuRegister(FatalErrorContext::STD_ABORT_MAGIC_VALUE);
        assert_eq!(
            report(&dump, &stack()).error_desc,
            FatalErrorContext::DATA_ABORT_ERROR_DESC
        );
        dump.cpu_gprs[27] = CpuRegister(8);
        assert_eq!(
            report(&dump, &stack()).error_desc,
            FatalErrorContext::STD_ABORT_ERROR_DESC
        );
        dump.error_desc = 0x100;
        assert_eq!(report(&dump, &stack()).error_desc, 0x100);
    }

    #[test]
    fn recognizes_panics() {
        let mut dump = ThreadExceptionDump {
            error_desc: 0x100,
            esr: PANIC_SYNDROME,
            ..Default::default()
        };
        dump.cpu_gprs[0] = CpuRegister(5);
        let report = report(&dump, &stack());
        assert_eq!(report.error_desc, FatalErrorContext::STD_ABORT_ERROR_DESC);
        assert_eq!(report.registers[0], 0);
    }

    #[test]
    fn recognizes_stack_overflows() {
        let mut dump = ThreadExceptionDump {
            error_desc: FatalErrorContext::DATA_ABORT_ERROR_DESC,
            sp: CpuRegister(STACK - 0x20),
            ..Default::default()
        };
        assert_eq!(
            report(&dump, &stack()).error_desc,
            FatalErrorContext::STACK_OVERFLOW_ERROR_DESC
        );
        dump.sp = CpuRegister(STACK - 0x1020);
        assert_eq!(
            report(&dump, &stack()).error_desc,
            FatalErrorContext::DATA_ABORT_ERROR_DESC
        );
    }
}
