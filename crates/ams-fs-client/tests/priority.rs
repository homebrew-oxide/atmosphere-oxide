// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The priority of threads for the service.

use ams_fs_client::*;
use ams_os::thread::current;
use ams_svc_user::simulation;

#[test]
fn the_priority_is_a_part_of_the_inline_context() {
    simulation::run(|| {
        let thread = current();
        thread.set_ipc_inline_context(0xABCD_EF18);
        for (raw, priority, bits) in [
            (PriorityRaw::Realtime, Priority::Realtime, 1),
            (PriorityRaw::Low, Priority::Low, 2),
            (PriorityRaw::Background, Priority::Low, 3),
            (PriorityRaw::Normal, Priority::Normal, 0),
        ] {
            set_priority_raw_on_current_thread(raw);
            assert_eq!(thread.ipc_inline_context(), 0xABCD_EF18 | bits);
            assert_eq!(priority_raw_on_current_thread(), raw);
            assert_eq!(priority_raw(thread), raw);
            assert_eq!(priority_on_current_thread(), priority);
        }
        set_priority(thread, Priority::Low);
        assert_eq!(priority(thread), Priority::Low);
        set_priority_on_current_thread(Priority::Realtime);
        assert_eq!(priority_raw(thread), PriorityRaw::Realtime);
    });
}
