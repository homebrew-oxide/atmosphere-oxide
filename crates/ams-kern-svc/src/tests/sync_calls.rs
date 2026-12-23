// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering::Relaxed;

use ams_kern_arch::user;
use ams_kern_base::{sched, thread as control};
use ams_results::svc;
use ams_svc::SvcId;

use super::*;

const FOREVER: u64 = u64::MAX;

fn store_handles(address: u64, handles: &[u64]) {
    let bytes: Vec<u8> = handles
        .iter()
        .flat_map(|&handle| (handle as u32).to_le_bytes())
        .collect();
    user::simulated::store(address, &bytes);
}

#[test]
fn signals_are_reset_once() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::ResetSignal;
        let other = Other::new();
        assert_errors(
            id,
            &[
                (&[BAD_HANDLE], svc::INVALID_HANDLE),
                (&[THIS_THREAD], svc::INVALID_HANDLE),
            ],
        );
        // The process has changed its state with its start.
        call(id, &[other.handle]).unwrap();
        assert_errors(id, &[(&[other.handle], svc::INVALID_STATE)]);
        other.end();
        assert_errors(
            SvcId::CloseHandle,
            &[(&[THIS_PROCESS], svc::INVALID_HANDLE)],
        );
    });
}

#[test]
fn threads_wait_for_objects() {
    const LIST: u64 = 0x6040_0000;
    let kernel = Kernel::new();
    user::simulated::map(LIST, 1);
    let waits = Arc::new(AtomicU32::new(0));
    kernel.run(BITS_64, move || {
        let id = SvcId::WaitSynchronization;
        let wait = |handles: &[u64], timeout| {
            store_handles(LIST, handles);
            let arguments = [0, LIST, handles.len() as u64, timeout, 0, 0, 0, 0];
            let [result, index, ..] = supervisor_call(id as u8, arguments);
            (index as u32 as i32, Error::check(result as u32))
        };
        let (write, read) = new_event();
        let (other_write, other_read) = new_event();
        assert_errors(
            id,
            &[
                (&[0, TOO_HIGH, 65, 0], svc::OUT_OF_RANGE),
                (&[0, TOO_HIGH, u64::MAX, 0], svc::OUT_OF_RANGE),
                (&[0, TOO_HIGH, 64, 0], svc::INVALID_POINTER),
                (&[0, TOO_HIGH - 4, 2, 0], svc::INVALID_POINTER),
                (&[0, UNMAPPED, 1, 0], svc::INVALID_POINTER),
                // Without handles nobody looks at the address.
                (&[0, TOO_HIGH, 0, 0], svc::TIMED_OUT),
                (&[0, TOO_HIGH, 0, 1000], svc::TIMED_OUT),
            ],
        );
        for bad in [BAD_HANDLE, 0, write, THIS_PROCESS, THIS_THREAD] {
            // An error does not set the index.
            assert_eq!(wait(&[read, bad], 0), (0, Err(svc::INVALID_HANDLE)));
        }
        assert_eq!(wait(&[read], 0), (-1, Err(svc::TIMED_OUT)));
        assert_eq!(wait(&[read, other_read], 1000), (-1, Err(svc::TIMED_OUT)));
        call(SvcId::SignalEvent, &[other_write]).unwrap();
        assert_eq!(wait(&[read, other_read], 0), (1, Ok(())));
        assert_eq!(wait(&[other_read, read, other_read], FOREVER), (0, Ok(())));
        assert_eq!(wait(&[read; 64], 0), (-1, Err(svc::TIMED_OUT)));
        let mut all = [read; 64];
        all[63] = other_read;
        assert_eq!(wait(&all, 0), (63, Ok(())));

        let waits = waits.clone();
        let count = waits.clone();
        let thread = new_thread(43, read, move |event| {
            store_handles(LIST + 0x800, &[event]);
            let arguments = [0, LIST + 0x800, 1, FOREVER, 0, 0, 0, 0];
            let [result, index, ..] = supervisor_call(id as u8, arguments);
            assert_eq!((result, index), (0, 0));
            count.fetch_add(1, Relaxed);
        });
        start(thread);
        assert_eq!(waits.load(Relaxed), 0);
        call(SvcId::SignalEvent, &[write]).unwrap();
        assert_eq!(waits.load(Relaxed), 1);
        assert_eq!(wait(&[thread], FOREVER), (0, Ok(())));
        close(thread);
    });
    user::simulated::unmap(LIST, 1);
}

#[test]
fn waits_are_cancelled() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::CancelSynchronization;
        assert_errors(
            id,
            &[
                (&[BAD_HANDLE], svc::INVALID_HANDLE),
                (&[THIS_PROCESS], svc::INVALID_HANDLE),
            ],
        );
        let wait = || {
            let arguments = [0, 0, 0, FOREVER, 0, 0, 0, 0];
            let [result, index, ..] = supervisor_call(SvcId::WaitSynchronization as u8, arguments);
            (index as u32 as i32, Error::check(result as u32))
        };
        // This is for the next wait.
        call(id, &[THIS_THREAD]).unwrap();
        assert_eq!(wait(), (-1, Err(svc::CANCELLED)));
        let thread = new_thread(43, 0, move |_| {
            assert_eq!(wait(), (-1, Err(svc::CANCELLED)));
        });
        start(thread);
        call(id, &[thread]).unwrap();
        join(thread);
    });
}

#[test]
fn threads_give_their_core_back() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let current = control::current();
        let region = current.user_region().unwrap();
        let synchronize = || {
            supervisor_call(SvcId::SynchronizePreemptionState as u8, [0; 8]);
        };
        region.interrupt_flag.store(1, Relaxed);
        // It has not lost the right to be interrupted.
        synchronize();
        assert_eq!(region.interrupt_flag.load(Relaxed), 1);

        let process = current::process();
        let core = ams_kern_arch::cpu::current_core();
        process.pin_current_thread(&mut sched::lock());
        let pinned = || sched::lock().pinned_thread(process.key(), core);
        assert_eq!(pinned(), Some(current.key()));
        synchronize();
        assert_eq!(pinned(), None);
        assert_eq!(region.interrupt_flag.load(Relaxed), 0);
    });
}
