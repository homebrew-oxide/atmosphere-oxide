// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::mem::offset_of;
use core::sync::atomic::{AtomicI64, AtomicU8, AtomicU16, AtomicU32};

use crate::ipc::MessageBuffer;

/// The memory of a thread that the kernel knows about.
///
/// The kernel can access every field at any time, so all of them are atomic.
#[repr(C)]
pub struct ThreadLocalRegion {
    pub message_buffer: [AtomicU32; 0x40],
    pub disable_count: AtomicU16,
    pub interrupt_flag: AtomicU16,
    pub cache_maintenance_flag: AtomicU8,
    pub thread_cpu_time: AtomicI64,
    pub thread_handle: AtomicU32,
    /// What follows belongs to the user mode runtime.
    pub user: [AtomicU32; 0x3B],
}

impl ThreadLocalRegion {
    pub const NUM_TLS_SLOTS: usize = 16;
    pub const MESSAGE_BUFFER_SIZE: usize = 0x100;

    #[doc(alias = "GetMessageBuffer")]
    pub fn message_buffer(&self) -> MessageBuffer<'_> {
        MessageBuffer::new(&self.message_buffer)
    }
}

const _: () = {
    assert!(size_of::<ThreadLocalRegion>() == 0x200);
    assert!(offset_of!(ThreadLocalRegion, disable_count) == 0x100);
    assert!(offset_of!(ThreadLocalRegion, interrupt_flag) == 0x102);
    assert!(offset_of!(ThreadLocalRegion, cache_maintenance_flag) == 0x104);
    assert!(offset_of!(ThreadLocalRegion, thread_cpu_time) == 0x108);
    assert!(offset_of!(ThreadLocalRegion, thread_handle) == 0x110);
};

impl fmt::Debug for ThreadLocalRegion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThreadLocalRegion").finish_non_exhaustive()
    }
}

/// Returns the region of the current thread. Only in user mode on Horizon does
/// the register hold it.
#[doc(alias = "GetThreadLocalRegion")]
#[cfg(any(target_arch = "aarch64", target_feature = "v7"))]
#[allow(unsafe_code)]
pub fn thread_local_region() -> *const ThreadLocalRegion {
    let region;
    // SAFETY: Reading the register has no effect besides the result.
    #[cfg(target_arch = "aarch64")]
    unsafe {
        core::arch::asm!("mrs {}, tpidrro_el0", out(reg) region, options(nomem, nostack, preserves_flags));
    }
    // SAFETY: As above.
    #[cfg(target_arch = "arm")]
    unsafe {
        core::arch::asm!("mrc p15, 0, {}, c13, c0, 3", out(reg) region, options(nomem, nostack, preserves_flags));
    }
    region
}
