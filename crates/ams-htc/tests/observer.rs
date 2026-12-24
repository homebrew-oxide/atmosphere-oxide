// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_htc::{Observer, Part};
use ams_svc_user::simulation::run;
use ams_svc_user::wait_synchronization;

/// Exactly one of the events is always signaled.
fn is_connected(observer: &Observer) -> bool {
    let signals = [observer.connect_event(), observer.disconnect_event()]
        .map(|event| wait_synchronization(&[event], 0).is_ok());
    assert_ne!(signals[0], signals[1]);
    signals[0]
}

#[test]
fn a_computer_needs_all_parts() {
    run(|| {
        let parts = [Part::Requests, Part::HostRequests, Part::Sockets];
        for last in parts {
            let observer = Observer::new();
            assert!(!is_connected(&observer));
            for part in parts.into_iter().filter(|part| *part != last) {
                observer.set_connected(part, true);
                assert!(!is_connected(&observer));
            }
            observer.set_connected(last, true);
            assert!(is_connected(&observer));
            observer.set_connected(last, false);
            assert!(!is_connected(&observer));
        }
    });
}
