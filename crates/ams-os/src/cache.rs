// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The data cache, for memory that hardware or the secure monitor accesses.

#[cfg(target_os = "horizon")]
pub use ams_svc_user::flush_entire_data_cache;

/// Writes a value to memory and removes it from the data cache.
///
/// Use it before hardware reads the value, and again before the program reads what hardware wrote.
/// `flush_entire_data_cache` is for everything at once.
#[doc(alias = "FlushDataCache")]
pub fn flush_data_cache<T: ?Sized>(data: &T) {
    #[cfg(target_os = "horizon")]
    horizon::flush(data);
    #[cfg(not(target_os = "horizon"))]
    let _ = data;
}

#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod horizon {
    use core::arch::asm;
    use core::sync::atomic::{Ordering::Relaxed, Ordering::SeqCst, compiler_fence};

    use ams_svc_user::with_thread_local_region;

    fn line_size() -> usize {
        let cache_type: usize;
        // SAFETY: User mode can read this register.
        unsafe {
            asm!("mrs {}, ctr_el0", out(reg) cache_type, options(nomem, nostack, preserves_flags))
        };
        4 << (cache_type >> 16 & 0xF)
    }

    pub fn flush<T: ?Sized>(data: &T) {
        let line_size = line_size();
        let start = core::ptr::from_ref(data).addr();
        let end = start + size_of_val(data);
        with_thread_local_region(|region| {
            // If the thread gets interrupted and moves to another core, the kernel has to finish the
            // cache operations first. This tells it that there are some.
            region.cache_maintenance_flag.store(1, Relaxed);
            compiler_fence(SeqCst);
            for line in (start & !(line_size - 1)..end).step_by(line_size) {
                // SAFETY: The line holds a part of the value, so it is mapped. Its contents stay.
                unsafe { asm!("dc civac, {}", in(reg) line, options(nostack, preserves_flags)) };
            }
            // SAFETY: A barrier only waits.
            unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
            compiler_fence(SeqCst);
            region.cache_maintenance_flag.store(0, Relaxed);
        });
    }
}
