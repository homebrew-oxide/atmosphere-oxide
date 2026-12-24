// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console with a program to debug.

#![allow(dead_code)]

pub mod interpreter;

use std::sync::{Mutex, PoisonError};

use ams_gdb_server::{DebugRegisters, GdbServer, Stream};
use ams_ncm_types::{ProgramId, ProgramLocation, StorageId};
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_os::{ClearMode, KernelEvent, set_target_firmware};
use ams_pm::{DebugMonitor, IDebugMonitorInterface, ResourceLimitGroup};
use ams_results::{Result, pm};
use ams_sf::{Object, ObjectPool, OutArray, OutCopyHandle, ServerManager, Session, TargetFirmware};
use ams_sm::{OverrideFlags, OverrideStatus};
use ams_svc_user::aarch64::ThreadContext;
use ams_svc_user::simulation::{self, OtherMemory, OtherProcess, OtherThread};
use ams_svc_user::{InfoType, MemoryPermission, MemoryState};

use interpreter::Interpreter;

pub const PROCESS: u64 = 0x86;
pub const PROGRAM: u64 = 0x0100_0000_0000_1234;
pub const CODE: u64 = 0x800_0000;
pub const READ_ONLY: u64 = CODE + 0x1000;
pub const DATA: u64 = 0x900_0000;
pub const THREAD: u64 = 0x100;

/// Counts to five in a loop with a call, and exits.
pub const LOOP: &[u32] = &[
    0xD280_0000, // 00: mov x0, #0
    0xD2A1_2001, // 04: mov x1, #DATA
    0x9100_0400, // 08: add x0, x0, #1
    0xF900_0020, // 0c: str x0, [x1]
    0xF940_0422, // 10: ldr x2, [x1, #8]
    0x9400_0005, // 14: bl 28
    0xF100_141F, // 18: cmp x0, #5
    0x54FF_FF61, // 1c: b.ne 08
    0xD400_00E1, // 20: svc #7
    0xD503_201F, // 24: nop
    0x9100_0863, // 28: add x3, x3, #2
    0xD65F_03C0, // 2c: ret
];

/// Runs forever.
pub const SPIN: &[u32] = &[
    0x9100_0400, // 00: add x0, x0, #1
    0x17FF_FFFF, // 04: b 00
];

/// The process manager.
struct Manager {
    is_homebrew: bool,
    /// A program that waits for the debugger.
    created: KernelEvent,
}

impl IDebugMonitorInterface for Manager {
    fn get_exception_process_id_list(&self, _process_ids: OutArray<'_, u64>) -> Result<u32> {
        Ok(0)
    }

    fn start_process(&self, process_id: u64) -> Result {
        simulation::with_process(process_id, |process| process.start_thread(main_thread()));
        Ok(())
    }

    fn get_process_id(&self, program_id: ProgramId) -> Result<u64> {
        match program_id.0 {
            PROGRAM => Ok(PROCESS),
            _ => Err(pm::PROCESS_NOT_FOUND),
        }
    }

    fn hook_to_create_process(&self, _program_id: ProgramId) -> Result<OutCopyHandle> {
        self.created.signal();
        Ok(OutCopyHandle::Kept(self.created.readable().unwrap()))
    }

    fn get_application_process_id(&self) -> Result<u64> {
        Ok(PROCESS)
    }

    fn hook_to_create_application_process(&self) -> Result<OutCopyHandle> {
        self.created.signal();
        Ok(OutCopyHandle::Kept(self.created.readable().unwrap()))
    }

    fn clear_hook(&self, _which: u32) -> Result {
        Ok(())
    }

    fn get_program_id(&self, _process_id: u64) -> Result<ProgramId> {
        Ok(ProgramId(PROGRAM))
    }

    fn get_process_info(
        &self,
        process_id: u64,
    ) -> Result<(OutCopyHandle, ProgramLocation, OverrideStatus)> {
        let flags = match self.is_homebrew {
            true => OverrideFlags::HBL,
            false => OverrideFlags::empty(),
        };
        Ok((
            simulation::process_handle(process_id).into(),
            ProgramLocation::new(ProgramId(PROGRAM), StorageId::SD_CARD),
            OverrideStatus {
                keys_held: 0,
                flags,
            },
        ))
    }

    fn get_current_limit_info(
        &self,
        _group: ResourceLimitGroup,
        _resource: u32,
    ) -> Result<(i64, i64)> {
        Ok((0, 0))
    }
}

pub fn main_thread() -> OtherThread {
    let context = ThreadContext {
        pc: CODE,
        sp: DATA + 0x1000,
        ..ThreadContext::default()
    };
    OtherThread::new(THREAD, DATA + 0xE00, context)
}

/// Returns a process with one thread that runs the code.
pub fn process(code: &[u32]) -> OtherProcess {
    let mut process = OtherProcess::new(PROCESS, PROGRAM, "count").with_program(Interpreter::new());
    process.threads.push(main_thread());

    let code = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    let mut path = vec![0; 4];
    path.extend(18_u32.to_le_bytes());
    path.extend(b"D:\\build/count.nss");
    let mut data = vec![0; 0x1000];
    data[8..16].copy_from_slice(&0x1122_3344_5566_7788_u64.to_le_bytes());
    process.memory = vec![
        OtherMemory::new(
            CODE,
            MemoryState::CODE,
            MemoryPermission::READ_EXECUTE,
            code,
        ),
        OtherMemory::new(READ_ONLY, MemoryState::CODE, MemoryPermission::READ, path),
        OtherMemory::new(
            DATA,
            MemoryState::NORMAL,
            MemoryPermission::READ_WRITE,
            data,
        ),
    ];
    process.info.extend([
        (InfoType::ALIAS_REGION_ADDRESS, 0x10_0000_0000),
        (InfoType::ALIAS_REGION_SIZE, 0x1000_0000),
        (InfoType::HEAP_REGION_ADDRESS, 0x20_0000_0000),
        (InfoType::HEAP_REGION_SIZE, 0x2000_0000),
        (InfoType::ASLR_REGION_ADDRESS, 0x800_0000),
        (InfoType::ASLR_REGION_SIZE, 0x7F_F800_0000),
        (InfoType::STACK_REGION_ADDRESS, 0x30_0000_0000),
        (InfoType::STACK_REGION_SIZE, 0x8000_0000),
    ]);
    process
}

pub fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

/// What the test needs from the console.
pub struct Console<S: 'static> {
    pub server: &'static GdbServer<S>,
    pub monitor: &'static DebugMonitor,
}

/// Runs a test on a console with a process manager and a server for GDB.
pub fn with_console<S: Stream>(is_homebrew: bool, test: impl FnOnce(Console<S>) + Send + 'static) {
    // The version is a global variable, so only one test can run at a time.
    static VERSION: Mutex<()> = Mutex::new(());
    let _guard = VERSION.lock().unwrap_or_else(PoisonError::into_inner);
    simulation::run(move || {
        set_target_firmware(TargetFirmware::CURRENT);
        let pool = shared(ObjectPool::<Manager, 1>::new());
        let manager = shared(ServerManager::<0, 1, 0x400, 0, 0>::new());
        let storage = shared(ThreadStorage::<0x8000>::new());
        let thread = storage
            .spawn(&ThreadOptions::new("pm", 16), || manager.run())
            .unwrap();
        let object: Object<dyn IDebugMonitorInterface> = pool
            .insert(Manager {
                is_homebrew,
                created: KernelEvent::create(ClearMode::Manual).unwrap(),
            })
            .unwrap();
        let session = Session::new(manager.connect(object).unwrap()).unwrap();

        test(Console {
            server: shared_server(),
            monitor: shared(DebugMonitor::from_session(session)),
        });
        manager.request_stop();
        thread.join();
    });
}

/// Creates a server in place, because it is too large for a stack.
fn shared_server<S: Stream>() -> &'static GdbServer<S> {
    let registers = shared(DebugRegisters::new());
    let mut server = Box::new_uninit();
    server.write(GdbServer::new(registers));
    // SAFETY: It was just written.
    Box::leak(unsafe { server.assume_init() })
}
