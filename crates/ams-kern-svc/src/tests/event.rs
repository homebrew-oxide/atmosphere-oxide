// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern_arch::gic::InterruptId;
use ams_kern_base::interrupt;
use ams_kern_base::simulation::set_pending_interrupt;
use ams_results::svc;
use ams_svc::SvcId;

use super::*;

#[test]
fn events_have_two_ends() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let (write, read) = new_event();
        let reset = |handle| call(SvcId::ResetSignal, &[handle]).map(drop);
        for id in [SvcId::SignalEvent, SvcId::ClearEvent] {
            assert_errors(
                id,
                &[
                    (&[BAD_HANDLE], svc::INVALID_HANDLE),
                    (&[THIS_THREAD], svc::INVALID_HANDLE),
                    (&[THIS_PROCESS], svc::INVALID_HANDLE),
                    (&[0], svc::INVALID_HANDLE),
                ],
            );
        }
        assert_errors(SvcId::SignalEvent, &[(&[read], svc::INVALID_HANDLE)]);
        for handle in [write, read] {
            call(SvcId::SignalEvent, &[write]).unwrap();
            call(SvcId::ClearEvent, &[handle]).unwrap();
            assert_eq!(reset(read), Err(svc::INVALID_STATE));
        }
        call(SvcId::SignalEvent, &[write]).unwrap();
        assert_eq!(reset(write), Err(svc::INVALID_HANDLE));
        assert_eq!(reset(read), Ok(()));
        close(write);
        assert_errors(SvcId::CloseHandle, &[(&[write], svc::INVALID_HANDLE)]);
        // Nobody can signal it anymore, but it still exists.
        assert_eq!(reset(read), Err(svc::INVALID_STATE));
        close(read);
    });
}

#[test]
fn events_need_a_limit_and_two_handles() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let limit = current::process().resource_limit().clone();
        limit.set_limit(Resource::Events, 0).unwrap();
        assert_errors(SvcId::CreateEvent, &[(&[], svc::LIMIT_REACHED)]);
        limit.set_limit(Resource::Events, 10).unwrap();

        let mut handles = std::vec![];
        loop {
            let (used, size) = current::process().handle_counts();
            if used + 1 == size {
                break;
            }
            handles.push(add(KernelObject::ResourceLimit(limit.clone())));
        }
        assert_errors(SvcId::CreateEvent, &[(&[], svc::OUT_OF_HANDLES)]);
        let (used, size) = current::process().handle_counts();
        assert_eq!(used + 1, size, "the first handle is left");
        slab::destroy_closed();
        assert_eq!(limit.accounts().current(Resource::Events), 0);
        close(handles.pop().unwrap());
        new_event();
        assert_errors(SvcId::CreateEvent, &[(&[], svc::OUT_OF_HANDLES)]);
    });
}

#[test]
fn interrupts_signal_an_event() {
    const EDGE: u64 = 0;
    const LEVEL: u64 = 1;
    // Interrupts 50 and 51.
    const INTERRUPTS: &[u32] = &[51 << 22 | 50 << 12 | 0x7FF];

    let kernel = Kernel::new();
    let may_use_interrupts = Start {
        capabilities: INTERRUPTS,
        ..Start::default()
    };
    kernel.run_with(may_use_interrupts, || {
        let id = SvcId::CreateInterruptEvent;
        assert_errors(
            id,
            &[
                (&[0, 52, 2], svc::INVALID_ENUM_VALUE),
                (&[0, 52, EDGE], svc::NOT_FOUND),
                (&[0, 1024, EDGE], svc::NOT_FOUND),
                (&[0, u64::MAX, EDGE], svc::NOT_FOUND),
            ],
        );
        let [event, ..] = call(id, &[0, 50, LEVEL]).unwrap();
        assert_eq!(call(id, &[0, 50, LEVEL]), Err(svc::BUSY));
        slab::destroy_closed();
        let reset = || call(SvcId::ResetSignal, &[event]).map(drop);
        assert_eq!(reset(), Err(svc::INVALID_STATE));
        // Without an interrupt, there is nothing to clear.
        call(SvcId::ClearEvent, &[event]).unwrap();
        assert_errors(SvcId::SignalEvent, &[(&[event], svc::INVALID_HANDLE)]);
        let interrupt = || {
            set_pending_interrupt(InterruptId::new(50).unwrap());
            assert!(interrupt::handle_next());
        };
        interrupt();
        assert_eq!(reset(), Ok(()));
        assert_eq!(reset(), Err(svc::INVALID_STATE));
        interrupt();
        call(SvcId::ClearEvent, &[event]).unwrap();
        assert_eq!(reset(), Err(svc::INVALID_STATE));
        close(event);
        slab::destroy_closed();
        let [event, ..] = call(id, &[0, 50, EDGE]).unwrap();
        close(event);
        slab::destroy_closed();
    });
}
