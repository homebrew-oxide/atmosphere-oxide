// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What a core has to remember while it has no power.
//!
//! The floating point registers are not part of it. They belong to processes, and
//! [`context`](super::context) has saved them before a thread of the kernel runs.

use core::arch::naked_asm;
use core::fmt;
use core::mem::{MaybeUninit, offset_of};

use super::registers::{read_register, write_register};
use super::{cpu, debug};
use crate::start::StartArguments;

/// The registers that a function of the kernel expects to keep, and those that a
/// core needs to handle an error.
#[derive(Clone, Copy)]
#[repr(C)]
struct CallRegisters {
    x19_to_x30: [u64; 12],
    sp: u64,
    thread: u64,
    exception_stack: u64,
    vectors: u64,
}

const _: () = assert!(offset_of!(CallRegisters, sp) == 0x60);
const _: () = assert!(offset_of!(CallRegisters, exception_stack) == 0x70);

macro_rules! system_registers {
    ($($name:ident)+) => {
        /// Registers that have the same value again after a core has slept. They
        /// are restored in this order.
        #[derive(Clone, Copy)]
        struct SystemRegisters { $($name: u64),+ }

        impl SystemRegisters {
            const EMPTY: Self = Self { $($name: 0),+ };

            fn read() -> Self {
                Self { $($name: read_register!($name)),+ }
            }

            /// # Safety
            ///
            /// The values must be from [`SystemRegisters::read`] on this core, and
            /// must still be right for the thread that runs.
            unsafe fn write(&self) {
                $(
                    // SAFETY: As the caller promises.
                    unsafe { write_register!($name, self.$name) };
                )+
            }
        }
    };
}

system_registers! {
    ttbr0_el1 contextidr_el1 tpidr_el0 tpidrro_el0 elr_el1 sp_el0 spsr_el1 cpacr_el1
    csselr_el1 cntkctl_el1 cntp_cval_el0 cntp_ctl_el0 daif
}

const MAX_COUNTERS: usize = 31;
const MAX_POINTS: usize = 16;

/// The registers of the performance monitor.
#[derive(Clone, Copy)]
struct Counters {
    control: u64,
    user_access: u64,
    selected: u64,
    cycle_filter: u64,
    enabled: u64,
    interrupts: u64,
    overflows: u64,
    cycles: u64,
    /// The value and the type of each counter.
    events: [(u64, u64); MAX_COUNTERS],
}

impl Counters {
    const EMPTY: Self = Self {
        control: 0,
        user_access: 0,
        selected: 0,
        cycle_filter: 0,
        enabled: 0,
        interrupts: 0,
        overflows: 0,
        cycles: 0,
        events: [(0, 0); MAX_COUNTERS],
    };

    /// Returns the number of the counters.
    #[doc(alias = "GetN")]
    fn count(&self) -> usize {
        (self.control >> 11) as usize & 0x1F
    }

    /// Chooses the counter that `pmxevcntr_el0` and `pmxevtyper_el0` access.
    fn select(index: usize) {
        // SAFETY: The caller restores the old value.
        unsafe { write_register!(pmselr_el0, index as u64) };
        cpu::synchronize_instructions();
    }

    /// Saves everything and stops the counters.
    fn save(&mut self) {
        self.control = read_register!(pmcr_el0);
        // SAFETY: This only stops the counters.
        unsafe { write_register!(pmcr_el0, 0u64) };
        cpu::synchronize_data_and_instructions();
        self.user_access = read_register!(pmuserenr_el0);
        self.selected = read_register!(pmselr_el0);
        self.cycle_filter = read_register!(pmccfiltr_el0);
        self.enabled = read_register!(pmcntenset_el0);
        self.interrupts = read_register!(pmintenset_el1);
        self.overflows = read_register!(pmovsset_el0);
        self.cycles = read_register!(pmccntr_el0);
        let count = self.count();
        for (index, (value, kind)) in self.events[..count].iter_mut().enumerate() {
            Self::select(index);
            *value = read_register!(pmxevcntr_el0);
            *kind = read_register!(pmxevtyper_el0);
        }
    }

    /// # Safety
    ///
    /// The values must be from [`Counters::save`] on this core.
    unsafe fn restore(&self) {
        const RESET_EVENTS: u64 = 1 << 1;
        const RESET_CYCLES: u64 = 1 << 2;
        const ALL: u64 = u32::MAX as u64;
        macro_rules! registers {
            ($($name:ident = $value:expr;)+) => {$(
                // SAFETY: The counters have no effect on the kernel, except for
                // interrupts that were allowed before.
                unsafe { write_register!($name, $value) };
            )+};
        }

        registers! {
            pmuserenr_el0 = 0u64;
            pmcr_el0 = RESET_EVENTS | RESET_CYCLES;
        }
        cpu::synchronize_data_and_instructions();
        registers! {
            pmovsclr_el0 = ALL;
            pmintenclr_el1 = ALL;
            pmcntenclr_el0 = ALL;
        }
        for (index, &(value, kind)) in self.events[..self.count()].iter().enumerate() {
            Self::select(index);
            registers! {
                pmxevcntr_el0 = value;
                pmxevtyper_el0 = kind;
            }
        }
        registers! {
            pmuserenr_el0 = self.user_access;
            pmselr_el0 = self.selected;
            pmccfiltr_el0 = self.cycle_filter;
            pmcntenset_el0 = self.enabled;
            pmintenset_el1 = self.interrupts;
            pmovsset_el0 = self.overflows;
            pmccntr_el0 = self.cycles;
        }
        cpu::synchronize_data_and_instructions();
        registers! { pmcr_el0 = self.control; }
        cpu::synchronize_data_and_instructions();
    }
}

/// The registers for debug exceptions.
#[derive(Clone, Copy)]
struct DebugRegisters {
    control: u64,
    /// The control and the value of each register.
    break_points: [(u64, u64); MAX_POINTS],
    watch_points: [(u64, u64); MAX_POINTS],
}

impl DebugRegisters {
    const EMPTY: Self = Self {
        control: 0,
        break_points: [(0, 0); MAX_POINTS],
        watch_points: [(0, 0); MAX_POINTS],
    };

    /// Turns debug exceptions off.
    fn disable() {
        // SAFETY: The kernel does not need them.
        unsafe { write_register!(mdscr_el1, 0u64) };
        cpu::synchronize_data_and_instructions();
    }

    /// Saves everything and turns debug exceptions off.
    fn save(&mut self) {
        let last = debug::last_registers();
        self.control = read_register!(mdscr_el1);
        for index in 0..=last.watch_point {
            self.watch_points[index as usize] = debug::watch_point(index);
        }
        for index in 0..=last.break_point {
            self.break_points[index as usize] = debug::break_point(index);
        }
        Self::disable();
    }

    /// # Safety
    ///
    /// The values must be from [`DebugRegisters::save`] on this core.
    unsafe fn restore(&self) {
        let last = debug::last_registers();
        Self::disable();
        // SAFETY: This only opens the lock that a core has after its start. It
        // would keep debug exceptions away.
        unsafe { write_register!(oslar_el1, 0u64) };
        cpu::synchronize_data_and_instructions();
        for index in 0..=last.watch_point {
            let (control, value) = self.watch_points[index as usize];
            debug::set_watch_point(index, control, value);
        }
        for index in 0..=last.break_point {
            let (control, value) = self.break_points[index as usize];
            debug::set_break_point(index, control, value);
        }
        // SAFETY: The kernel has chosen this value for the thread that runs.
        unsafe { write_register!(mdscr_el1, self.control) };
        cpu::synchronize_data_and_instructions();
    }
}

/// The registers of one core.
#[doc(alias = "SavedSystemRegisters", alias = "g_sleep_buffers")]
pub struct CoreState {
    call: CallRegisters,
    system: SystemRegisters,
    counters: Counters,
    debug: DebugRegisters,
}

impl CoreState {
    pub const EMPTY: Self = Self {
        call: CallRegisters {
            x19_to_x30: [0; 12],
            sp: 0,
            thread: 0,
            exception_stack: 0,
            vectors: 0,
        },
        system: SystemRegisters::EMPTY,
        counters: Counters::EMPTY,
        debug: DebugRegisters::EMPTY,
    };

    /// Saves everything that [`CoreState::sleep`] does not keep. Until
    /// [`CoreState::restore`], the core counts no events and has no debug
    /// exceptions. Interrupts must be disabled.
    #[doc(alias = "Save")]
    pub fn save(&mut self) {
        self.system = SystemRegisters::read();
        self.counters.save();
        self.debug.save();
    }

    /// Restores what [`CoreState::save`] has saved.
    ///
    /// # Safety
    ///
    /// The same thread must have called [`CoreState::save`] on this core, and
    /// interrupts must have been disabled since then.
    #[doc(alias = "Restore")]
    pub unsafe fn restore(&self) {
        // SAFETY: The caller promises that the values are still right.
        unsafe { self.debug.restore() };
        // SAFETY: As above.
        unsafe { self.counters.restore() };
        // SAFETY: As above.
        unsafe { self.system.write() };
        cpu::synchronize_data_and_instructions();
        cpu::invalidate_tlb();
    }

    /// Returns what the core needs at its next start to continue in
    /// [`CoreState::sleep`].
    pub fn start_arguments(&self) -> StartArguments {
        let entry = (resume as *const ()).expose_provenance() as u64;
        let argument = (&raw const self.call).expose_provenance() as u64;
        StartArguments::new(0, entry, argument)
    }

    /// Calls `turn_off`, and returns when the core has started again with the
    /// [`CoreState::start_arguments`], or when `turn_off` returns because the core
    /// did not lose its registers.
    ///
    /// Nothing that `turn_off` owns is dropped if the core has lost its power.
    ///
    /// # Safety
    ///
    /// Between [`CoreState::save`] and [`CoreState::restore`], the core may start
    /// only once with the arguments, and only if `turn_off` does not return.
    #[doc(alias = "CpuSleepHandler")]
    pub unsafe fn sleep<F: FnOnce()>(&mut self, turn_off: F) {
        extern "C-unwind" fn call<F: FnOnce()>(function: *mut ()) {
            // SAFETY: This is `turn_off`, which nothing else uses.
            let function = unsafe { function.cast::<F>().read() };
            function();
        }
        let mut turn_off = MaybeUninit::new(turn_off);
        let turn_off = turn_off.as_mut_ptr().cast();
        // SAFETY: `call` gets what it expects. The caller promises that this
        // continues once.
        unsafe { save_and_call(&mut self.call, call::<F>, turn_off) };
    }
}

impl fmt::Debug for CoreState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CoreState(..)")
    }
}

/// Saves the registers for [`resume`], and calls a function with an argument.
#[unsafe(naked)]
unsafe extern "C-unwind" fn save_and_call(
    registers: *mut CallRegisters,
    function: extern "C-unwind" fn(*mut ()),
    argument: *mut (),
) {
    naked_asm!(
        "stp x19, x20, [x0, #0x00]",
        "stp x21, x22, [x0, #0x10]",
        "stp x23, x24, [x0, #0x20]",
        "stp x25, x26, [x0, #0x30]",
        "stp x27, x28, [x0, #0x40]",
        "stp x29, x30, [x0, #0x50]",
        "mov x3, sp",
        "mrs x4, tpidr_el1",
        "stp x3, x4, [x0, #0x60]",
        "mrs x3, cntv_cval_el0",
        "mrs x4, vbar_el1",
        "stp x3, x4, [x0, #0x70]",
        "stp x29, x30, [sp, #-0x10]!",
        "mov x29, sp",
        "mov x0, x2",
        "blr x1",
        "ldp x29, x30, [sp], #0x10",
        "ret",
    )
}

/// Continues after [`save_and_call`] with the registers that it saved.
#[doc(alias = "ResumeEntry")]
#[unsafe(naked)]
unsafe extern "C" fn resume(registers: *const CallRegisters) {
    naked_asm!(
        "ldp x3, x4, [x0, #0x70]",
        "msr cntv_cval_el0, x3",
        "msr vbar_el1, x4",
        "ldp x3, x4, [x0, #0x60]",
        "mov sp, x3",
        "msr tpidr_el1, x4",
        "dsb sy",
        "isb",
        "ldp x19, x20, [x0, #0x00]",
        "ldp x21, x22, [x0, #0x10]",
        "ldp x23, x24, [x0, #0x20]",
        "ldp x25, x26, [x0, #0x30]",
        "ldp x27, x28, [x0, #0x40]",
        "ldp x29, x30, [x0, #0x50]",
        "ret",
    )
}
