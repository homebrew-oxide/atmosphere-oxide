// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::svc;
use ams_svc::SvcId;

use super::*;

const RUNNABLE: u64 = 0;
const PAUSED: u64 = 1;

#[test]
fn threads_can_be_paused() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::SetThreadActivity;
        let other = Other::new();
        let (event, _) = new_event();
        let thread = new_thread(45, 0, |_| {});
        assert_errors(
            id,
            &[
                (&[BAD_HANDLE, 2], svc::INVALID_ENUM_VALUE),
                (&[BAD_HANDLE, PAUSED], svc::INVALID_HANDLE),
                (&[event, PAUSED], svc::INVALID_HANDLE),
                (&[THIS_PROCESS, PAUSED], svc::INVALID_HANDLE),
                (&[other.thread, PAUSED], svc::INVALID_HANDLE),
                (&[THIS_THREAD, PAUSED], svc::BUSY),
                // It has not started.
                (&[thread, PAUSED], svc::INVALID_STATE),
            ],
        );
        start(thread);
        call(id, &[thread, PAUSED]).unwrap();
        assert_eq!(call(id, &[thread, PAUSED]), Err(svc::INVALID_STATE));
        call(id, &[thread, RUNNABLE]).unwrap();
        assert_eq!(call(id, &[thread, RUNNABLE]), Err(svc::INVALID_STATE));
        join(thread);
        other.end();
    });
}

#[test]
fn processes_can_be_paused() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::SetProcessActivity;
        let other = Other::new();
        assert_errors(
            id,
            &[
                (&[BAD_HANDLE, 2], svc::INVALID_ENUM_VALUE),
                (&[BAD_HANDLE, PAUSED], svc::INVALID_HANDLE),
                (&[other.thread, PAUSED], svc::INVALID_HANDLE),
                (&[THIS_THREAD, PAUSED], svc::INVALID_HANDLE),
                (&[THIS_PROCESS, PAUSED], svc::BUSY),
                (&[other.handle, RUNNABLE], svc::INVALID_STATE),
            ],
        );
        call(id, &[other.handle, PAUSED]).unwrap();
        assert_eq!(call(id, &[other.handle, PAUSED]), Err(svc::INVALID_STATE));
        call(id, &[other.handle, RUNNABLE]).unwrap();
        other.end();
    });
}
