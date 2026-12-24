// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The registers of the processor for breakpoints and watchpoints. Each core has its own.

use core::fmt;
use core::ops::Range;

use ams_os::thread::{HIGHEST_PRIORITY, ThreadOptions, ThreadStorage};
use ams_os::{MessageQueue, Mutex, expect_success};
use ams_results::{Result, dmnt, svc};
use ams_svc_user::{
    Handle, HardwareBreakPointRegisterName as Register, OwnedHandle, set_hardware_break_point,
    set_thread_core_mask,
};

const CORE_COUNT: i32 = 4;

const ENABLE: u64 = 1 << 0;
const ANY_BYTE: u64 = 0xF << 5;
const LINKED_ADDRESS: u64 = 1 << 20;
const LINKED_CONTEXT: u64 = 3 << 20;

/// A watchpoint can have no more bytes than this.
const MAX_WATCHED_SIZE: u64 = 0x8000_0000;

/// Accesses that stop the program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Access {
    pub read: bool,
    pub write: bool,
}

/// Returns whether one register can watch a range of memory.
#[doc(alias = "IsValidWatchPoint")]
pub fn is_watchable(address: u64, size: u64) -> bool {
    match size {
        0 => false,
        1..=8 => address / 8 == address.wrapping_add(size - 1) / 8,
        _ => size <= MAX_WATCHED_SIZE && size.is_power_of_two() && address.is_multiple_of(size),
    }
}

/// Returns the values of the control and the address register for a watchpoint.
#[doc(alias = "SetDataBreakPoint")]
fn watchpoint(address: u64, size: u64, access: Access, context: u32) -> (u64, u64) {
    let (address, bytes, mask) = match size {
        ..=8 => (address & !7, ((1 << size) - 1) << (address & 7), 0),
        _ => (address, 0xFF, u64::from(size.trailing_zeros())),
    };
    let access = u64::from(access.read) | u64::from(access.write) << 1;
    let control = mask << 24 | u64::from(context) << 16 | bytes << 5 | access << 3 | ENABLE;
    (control, address)
}

/// What the breakpoint registers of the processor can do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Layout {
    /// The number of breakpoint registers.
    count: u32,
    /// The first register that can also compare the process. All that follow can do it too.
    first_context: u32,
}

impl Layout {
    #[doc(alias = "CountBreakPointRegisters")]
    fn detect() -> Self {
        let registers = Register::I0.0..=Register::I15.0;
        let count = registers
            .take_while(|register| set(Register(*register), 0, 0).is_ok())
            .count() as u32;

        // The kernel looks at the process only for registers that can compare it. The current
        // process is none that it accepts.
        let contexts = (0..count).rev().take_while(|register| {
            let register = Register(*register);
            let control = LINKED_CONTEXT | ANY_BYTE | ENABLE;
            let result = set(register, control, Handle::CURRENT_PROCESS.0.into());
            let _ = set(register, 0, 0);
            result.is_ok() || result == Err(svc::INVALID_HANDLE)
        });
        Self {
            count,
            first_context: count - contexts.count() as u32,
        }
    }
}

/// Changes a register of the current core.
#[allow(unsafe_code)]
fn set(register: Register, control: u64, value: u64) -> Result {
    // SAFETY: Breakpoints with a process only stop that process, which has a debugger. The other
    // values clear a register or are those that the kernel refuses.
    unsafe { set_hardware_break_point(register, control, value) }
}

struct Request {
    register: Register,
    control: u64,
    value: u64,
}

/// Access to the registers of all cores.
#[doc(alias = "HardwareBreakPointManager")]
pub struct DebugRegisters {
    /// It is known after the thread started.
    layout: Mutex<Option<Layout>>,
    requests: MessageQueue<Request, 2>,
    responses: MessageQueue<Result, 2>,
    thread: ThreadStorage<0x4000>,
}

impl fmt::Debug for DebugRegisters {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DebugRegisters").finish_non_exhaustive()
    }
}

impl Default for DebugRegisters {
    fn default() -> Self {
        Self::new()
    }
}

impl DebugRegisters {
    pub const fn new() -> Self {
        Self {
            layout: Mutex::new(None),
            requests: MessageQueue::new(),
            responses: MessageQueue::new(),
            thread: ThreadStorage::new(),
        }
    }

    /// Finds out what the processor can do, and starts the thread that visits the cores.
    #[doc(alias = "EnsureMultiCoreStarted")]
    fn layout(&'static self) -> Layout {
        *self.layout.lock().get_or_insert_with(|| {
            let options = ThreadOptions::new("dmnt.MultiCore", HIGHEST_PRIORITY - 1);
            // It runs as long as the program.
            let _ = expect_success(self.thread.spawn(&options, || self.serve()));
            Layout::detect()
        })
    }

    #[doc(alias = "MultiCoreThread")]
    fn serve(&self) {
        loop {
            let request = self.requests.receive();
            let result = (0..CORE_COUNT).try_for_each(|core| {
                expect_success(set_thread_core_mask(
                    Handle::CURRENT_THREAD,
                    core,
                    1 << core,
                ));
                set(request.register, request.control, request.value)
            });
            self.responses.send(result);
        }
    }

    /// Changes a register of every core.
    #[doc(alias = "SetHardwareBreakPoint")]
    #[doc(alias = "SendMultiCoreRequest")]
    fn set_everywhere(&self, register: Register, control: u64, value: u64) -> Result {
        self.requests.send(Request {
            register,
            control,
            value,
        });
        self.responses.receive().map_err(|_| dmnt::UNKNOWN)
    }

    /// Lets a register compare the process, for breakpoints that refer to it.
    #[doc(alias = "SetContextBreakPoint")]
    fn set_context(&self, context: u32, debug: &OwnedHandle) -> Result {
        let control = LINKED_CONTEXT | ANY_BYTE | ENABLE;
        self.set_everywhere(Register(context), control, debug.raw().0.into())
    }

    /// Returns the numbers of the breakpoints. The registers that compare the process are not
    /// among them.
    pub fn breakpoints(&'static self) -> Range<usize> {
        0..self.layout().first_context as usize
    }

    /// Stops the process in front of an instruction.
    #[doc(alias = "SetExecutionBreakPoint")]
    pub fn set_breakpoint(
        &'static self,
        index: usize,
        debug: &OwnedHandle,
        address: u64,
    ) -> Result {
        let context = self.layout().first_context;
        self.set_context(context, debug)?;
        let control = LINKED_ADDRESS | u64::from(context) << 16 | ANY_BYTE | ENABLE;
        self.set_everywhere(Register(index as u32), control, address)
    }

    pub fn clear_breakpoint(&'static self, index: usize) -> Result {
        let context = self.layout().first_context;
        let control = LINKED_ADDRESS | u64::from(context) << 16 | ANY_BYTE;
        self.set_everywhere(Register(index as u32), control, 0)
    }

    /// Stops the process when it accesses memory.
    pub fn set_watchpoint(
        &'static self,
        index: usize,
        debug: &OwnedHandle,
        address: u64,
        size: u64,
        access: Access,
    ) -> Result {
        let context = self.watchpoint_context();
        self.set_context(context, debug)?;
        if !is_watchable(address, size) {
            return Err(svc::INVALID_ARGUMENT);
        }
        let (control, address) = watchpoint(address, size, access, context);
        self.set_everywhere(Register(Register::D0.0 + index as u32), control, address)
    }

    pub fn clear_watchpoint(&'static self, index: usize) -> Result {
        let control = u64::from(self.watchpoint_context()) << 16;
        self.set_everywhere(Register(Register::D0.0 + index as u32), control, 0)
    }

    #[doc(alias = "GetWatchPointContextRegister")]
    fn watchpoint_context(&'static self) -> u32 {
        self.layout().first_context + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WRITE: Access = Access {
        read: false,
        write: true,
    };
    const ANY: Access = Access {
        read: true,
        write: true,
    };

    #[test]
    fn small_ranges_stay_in_eight_bytes_and_large_ones_are_aligned() {
        assert!(!is_watchable(0x1000, 0));
        assert!(is_watchable(0x1007, 1));
        assert!(!is_watchable(0x1007, 2));
        assert!(is_watchable(0x1000, 8));
        assert!(!is_watchable(0x1001, 8));
        assert!(!is_watchable(u64::MAX, 2));
        assert!(is_watchable(0x1000, 0x1000));
        assert!(!is_watchable(0x1000, 0x1001));
        assert!(!is_watchable(0x800, 0x1000));
        assert!(is_watchable(0, 0x8000_0000));
        assert!(!is_watchable(0, 0x1_0000_0000));
    }

    #[test]
    fn watchpoints_select_bytes_or_a_mask() {
        assert_eq!(watchpoint(0x1004, 4, WRITE, 5), (0x51E11, 0x1000));
        assert_eq!(watchpoint(0x1000, 8, ANY, 5), (0x51FF9, 0x1000));
        assert_eq!(watchpoint(0x1000, 16, WRITE, 5), (0x0405_1FF1, 0x1000));
    }
}
