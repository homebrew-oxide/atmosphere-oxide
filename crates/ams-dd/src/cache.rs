// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// Keeps memory and the data cache in step for devices that access memory on
/// their own.
///
/// Every operation covers all cache lines that the buffer touches.
pub trait DataCache {
    /// Writes changed cache lines back to memory.
    #[doc(alias = "StoreDataCache")]
    fn store(&self, buffer: &[u8]);

    /// Writes changed cache lines back to memory and drops them.
    #[doc(alias = "FlushDataCache")]
    fn flush(&self, buffer: &[u8]);

    /// Drops the cache lines, so that the next read sees what a device wrote.
    ///
    /// Implementations must not lose data next to the buffer.
    #[doc(alias = "InvalidateDataCache")]
    fn invalidate(&self, buffer: &mut [u8]);
}

impl<C: DataCache + ?Sized> DataCache for &C {
    fn store(&self, buffer: &[u8]) {
        (**self).store(buffer);
    }

    fn flush(&self, buffer: &[u8]) {
        (**self).flush(buffer);
    }

    fn invalidate(&self, buffer: &mut [u8]) {
        (**self).invalidate(buffer);
    }
}

/// Keeps the compiler from moving memory accesses across this point.
///
/// `core::sync::atomic::compiler_fence` does the same, but on ARMv4T it becomes
/// a call of `__sync_synchronize`, which every program would have to define.
#[inline(always)]
pub fn compiler_barrier() {
    // SAFETY: The assembly is empty. The compiler only has to assume that it
    // accesses memory.
    unsafe {
        core::arch::asm!("", options(nostack, preserves_flags));
    }
}

/// The data cache of the CPU, for privileged code and for programs on a
/// development host.
#[cfg(any(target_arch = "aarch64", target_arch = "x86", target_arch = "x86_64"))]
#[derive(Clone, Copy, Debug, Default)]
pub struct CpuCache;

#[cfg(target_arch = "aarch64")]
impl DataCache for CpuCache {
    fn store(&self, buffer: &[u8]) {
        for_each_line(buffer, |line| {
            // SAFETY: The line belongs to a live buffer, and cleaning it does
            // not change what the program can observe.
            unsafe {
                core::arch::asm!("dc cvac, {}", in(reg) line, options(nostack, preserves_flags));
            }
        });
    }

    fn flush(&self, buffer: &[u8]) {
        for_each_line(buffer, |line| {
            // SAFETY: As for `store`. Changed lines are written back first.
            unsafe {
                core::arch::asm!("dc civac, {}", in(reg) line, options(nostack, preserves_flags));
            }
        });
    }

    /// This also writes changed lines back, because lines at the ends can hold
    /// other data.
    fn invalidate(&self, buffer: &mut [u8]) {
        self.flush(buffer);
    }
}

/// Returns the smallest line size of the data caches.
#[cfg(all(target_arch = "aarch64", not(target_os = "macos")))]
fn line_size() -> usize {
    let ctr: usize;
    // SAFETY: Reading the cache type register has no side effects.
    unsafe {
        core::arch::asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack, preserves_flags));
    }
    4 << ((ctr >> 16) & 0xF)
}

/// macOS does not let programs read the register. No Mac has smaller lines, and
/// visiting a line twice does no harm.
#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
fn line_size() -> usize {
    64
}

#[cfg(target_arch = "aarch64")]
fn for_each_line(buffer: &[u8], operation: impl Fn(usize)) {
    // An empty slice can have any address, also one that is not mapped.
    if buffer.is_empty() {
        return;
    }

    let line_size = line_size();
    let range = buffer.as_ptr_range();
    let start = range.start.addr() & !(line_size - 1);
    (start..range.end.addr())
        .step_by(line_size)
        .for_each(operation);

    // SAFETY: A barrier only waits.
    unsafe {
        core::arch::asm!("dsb sy", options(nostack, preserves_flags));
    }
}

/// These processors keep their caches in step with devices, and user mode has no
/// instructions for it.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
impl DataCache for CpuCache {
    fn store(&self, _: &[u8]) {}

    fn flush(&self, _: &[u8]) {}

    fn invalidate(&self, _: &mut [u8]) {}
}

/// The data cache of the CPU, for user processes.
///
/// It tells the kernel about running maintenance, which then finishes the
/// operation on the old core before the thread moves to another one.
#[cfg(target_arch = "aarch64")]
#[derive(Clone, Copy, Debug)]
pub struct ProcessCache(());

#[cfg(target_arch = "aarch64")]
impl ProcessCache {
    /// # Safety
    ///
    /// The code must run in a user process on the Horizon kernel, or one that
    /// provides the same thread local region.
    pub const unsafe fn new() -> Self {
        Self(())
    }

    fn with_flag(self, operation: impl FnOnce()) {
        use core::sync::atomic::Ordering;

        // SAFETY: `new` promises that the kernel provides the region, which
        // lives as long as the thread.
        let region = unsafe { &*ams_svc::thread_local_region() };
        region.cache_maintenance_flag.store(1, Ordering::SeqCst);
        operation();
        region.cache_maintenance_flag.store(0, Ordering::SeqCst);
    }
}

#[cfg(target_arch = "aarch64")]
impl DataCache for ProcessCache {
    fn store(&self, buffer: &[u8]) {
        self.with_flag(|| CpuCache.store(buffer));
    }

    fn flush(&self, buffer: &[u8]) {
        self.with_flag(|| CpuCache.flush(buffer));
    }

    fn invalidate(&self, buffer: &mut [u8]) {
        self.with_flag(|| CpuCache.invalidate(buffer));
    }
}
