// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Work on threads of its own.

use alloc::sync::Arc;
use core::iter;
use core::sync::atomic::{AtomicBool, Ordering};

use ams_err::ErrorContext;
use ams_ncm::install::PackageSystemUpdateTask;
use ams_os::thread::{JoinHandle, ThreadStorage, system};
use ams_os::{ClearMode, KernelEvent, Mutex};
use ams_results::{Result, ncm, nim, ns};
use ams_sf::{MapAlias, OutCopyHandle, OutStruct};
use ams_svc::Handle;

use crate::IAsyncResult;

#[doc(alias = "AsyncThreadStackSize")]
const STACK_SIZE: usize = 32 << 10;
#[doc(alias = "AsyncThreadCount")]
const THREAD_COUNT: usize = 1;

/// The threads for all tasks.
#[doc(alias = "GetAsyncThreadAllocator")]
static THREADS: ThreadAllocator<THREAD_COUNT> = ThreadAllocator::new();

struct ThreadAllocator<const COUNT: usize> {
    is_used: [AtomicBool; COUNT],
    storages: [ThreadStorage<STACK_SIZE>; COUNT],
}

impl<const COUNT: usize> ThreadAllocator<COUNT> {
    const fn new() -> Self {
        Self {
            is_used: [const { AtomicBool::new(false) }; COUNT],
            storages: [const { ThreadStorage::new() }; COUNT],
        }
    }

    fn allocate(&'static self) -> Result<AllocatedThread> {
        iter::zip(&self.is_used, &self.storages)
            .find(|(is_used, _)| !is_used.swap(true, Ordering::Acquire))
            .map(|(is_used, storage)| AllocatedThread { is_used, storage })
            .ok_or(ns::OUT_OF_MAX_RUNNING_TASK)
    }
}

/// A place for a thread. The thread has to end before the drop.
#[doc(alias = "ThreadInfo")]
struct AllocatedThread {
    is_used: &'static AtomicBool,
    storage: &'static ThreadStorage<STACK_SIZE>,
}

impl Drop for AllocatedThread {
    fn drop(&mut self) {
        self.is_used.store(false, Ordering::Release);
    }
}

struct Outcome {
    result: Mutex<Result>,
    /// Is signaled at the end.
    event: KernelEvent,
}

/// Copies the contents of an update to the console.
#[doc(alias = "AsyncPrepareSdCardUpdateImpl")]
pub struct PrepareUpdate {
    task: Arc<PackageSystemUpdateTask>,
    outcome: Arc<Outcome>,
    thread: Option<JoinHandle>,
    /// Is free again after the end of the thread.
    _place: AllocatedThread,
}

impl PrepareUpdate {
    #[doc(alias = "Run")]
    pub fn start(task: Arc<PackageSystemUpdateTask>) -> Result<Self> {
        let place = THREADS.allocate()?;
        let outcome = Arc::new(Outcome {
            result: Mutex::new(Ok(())),
            event: KernelEvent::create(ClearMode::Manual)?,
        });
        let options = system::MITM_SYSUPDATER_ASYNC_PREPARE_SD_CARD_UPDATE_TASK.options();
        let main = {
            let (task, outcome) = (task.clone(), outcome.clone());
            move || {
                *outcome.result.lock() = task.prepare_and_execute();
                outcome.event.signal();
            }
        };
        let thread = place.storage.spawn(&options, main)?;
        Ok(Self {
            task,
            outcome,
            thread: Some(thread),
            _place: place,
        })
    }

    /// Returns the handle for clients that wait.
    #[doc(alias = "GetEvent")]
    pub fn event(&self) -> OutCopyHandle {
        OutCopyHandle::Kept(self.outcome.event.readable().unwrap_or(Handle::INVALID))
    }
}

impl Drop for PrepareUpdate {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            thread.join();
        }
    }
}

/// Returns the error that clients know for a cancellation.
#[doc(alias = "ToAsyncResult")]
fn to_async_result(result: Result) -> Result {
    match result {
        Err(nim::HTTP_CONNECTION_CANCELED) => Err(ns::CANCELED),
        Err(error) if ncm::INSTALL_TASK_CANCELLED.contains(error) => Err(ns::CANCELED),
        result => result,
    }
}

impl IAsyncResult for PrepareUpdate {
    fn get(&self) -> Result {
        to_async_result(*self.outcome.result.lock())
    }

    fn cancel(&self) -> Result {
        self.task.cancel();
        Ok(())
    }

    fn get_error_context(&self, mut context: OutStruct<'_, ErrorContext, MapAlias>) -> Result {
        context.write(&ErrorContext::NONE);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ams_results::fs;

    use super::*;

    #[test]
    fn each_place_has_one_thread() {
        static THREADS: ThreadAllocator<2> = ThreadAllocator::new();
        let first = THREADS.allocate().unwrap();
        let second = THREADS.allocate().unwrap();
        assert!(!core::ptr::eq(first.storage, second.storage));
        let result = THREADS.allocate().map(|_| ());
        assert_eq!(result, Err(ns::OUT_OF_MAX_RUNNING_TASK));

        let storage = first.storage;
        drop(first);
        let third = THREADS.allocate().unwrap();
        assert!(core::ptr::eq(third.storage, storage));
    }

    #[test]
    fn cancellations_have_one_error() {
        for error in [
            nim::HTTP_CONNECTION_CANCELED,
            ncm::INSTALL_TASK_CANCELLED.error(),
            ncm::WRITE_PLACE_HOLDER_CANCELLED,
        ] {
            assert_eq!(to_async_result(Err(error)), Err(ns::CANCELED));
        }
        for result in [Ok(()), Err(fs::PATH_NOT_FOUND)] {
            assert_eq!(to_async_result(result), result);
        }
    }
}
