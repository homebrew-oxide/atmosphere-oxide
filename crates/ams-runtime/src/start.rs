// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::UnsafeCell;
use core::ops::Range;

use ams_os::thread::register_main_thread;
use ams_os::{expect_success, set_target_firmware};
use ams_svc::{Handle, InfoType, MesosphereMetaInfo};
use ams_svc_user::{exit_process, info, query_memory};
use nx_sys::start::{run_initializers, set_exception_handler};

use crate::{SystemModule, crash};

/// Without optimization the crash report exists several times on the stack.
const EXCEPTION_STACK_SIZE: usize = if cfg!(debug_assertions) {
    0x4000
} else {
    0x1000
};

#[repr(C, align(16))]
struct ExceptionStack(UnsafeCell<[u8; EXCEPTION_STACK_SIZE]>);

// SAFETY: only `start` uses the memory, once.
unsafe impl Sync for ExceptionStack {}

static EXCEPTION_STACK: ExceptionStack = ExceptionStack(UnsafeCell::new([0; EXCEPTION_STACK_SIZE]));

/// Returns the addresses of the stack that the handler for exceptions runs on.
pub fn exception_stack_region() -> Range<u64> {
    let start = EXCEPTION_STACK.0.get().addr() as u64;
    start..start + EXCEPTION_STACK_SIZE as u64
}

/// Runs a system module.
///
/// # Safety
///
/// Only the entry point may call it, once, with the handle of the main thread.
#[doc(alias("InitializeForStratosphere", "__appInit"))]
pub unsafe fn start<M: SystemModule>(main_thread: u32, name: &'static str) -> ! {
    let on_stack = 0u8;
    let (stack, _) = expect_success(query_memory((&raw const on_stack).addr()));
    // SAFETY: the caller promises that this is the main thread and its handle.
    unsafe {
        register_main_thread(
            Handle(main_thread),
            stack.base_address as usize,
            stack.size as usize,
        );
    }
    // SAFETY: this is the only reference to the memory.
    let exception_stack: &'static mut [u8] = unsafe { &mut *EXCEPTION_STACK.0.get() };
    set_exception_handler(crash::handle_exception::<M>, exception_stack, false);

    ams_diag::set_process_name(name);
    set_target_firmware(M::target_firmware());
    let kernel_version = info(
        InfoType::MESOSPHERE_META,
        Handle::INVALID,
        MesosphereMetaInfo::KERNEL_VERSION.0,
    );
    assert!(kernel_version.is_ok(), "the kernel is not mesosphere");

    // SAFETY: this runs once, and the initializers can use everything that `ams-os` has.
    unsafe { run_initializers() };

    M::initialize();
    M::main();
    M::finalize();
    exit_process()
}
