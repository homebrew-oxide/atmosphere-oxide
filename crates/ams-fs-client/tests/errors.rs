// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Which errors end the program. The settings are the same for the whole program, so this is one
//! test in its own file.

mod common;

use ams_fs_client::*;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::{Error, fs};
use ams_svc_user::simulation;
use common::{Tree, assert_aborts, shared};

/// All programs handle this error.
const COMMON: Error = fs::PATH_NOT_FOUND;
/// Only programs of the system handle this error.
const SYSTEM: Error = fs::SD_CARD_NOT_PRESENT;
/// No program handles this error.
const UNEXPECTED: Error = fs::NOT_MOUNTED;

fn needed() -> [bool; 3] {
    [COMMON, SYSTEM, UNEXPECTED].map(is_abort_needed)
}

#[test]
fn programs_choose_the_errors_that_end_them() {
    simulation::run(|| {
        assert_eq!(needed(), [false, false, true]);
        register("errors", Box::new(Tree::new()), None).unwrap();
        assert_eq!(entry_type("errors:/a"), Err(COMMON));
        assert_aborts(UNEXPECTED, || entry_type("nothing:/a"));

        set_result_handled_by_application(true);
        assert_eq!(needed(), [false, true, true]);

        {
            let _disabler = ScopedAutoAbortDisabler::new();
            assert_eq!(needed(), [false; 3]);
            {
                let _handler = ScopedResultHandler::new(|_| AbortSpecifier::Abort);
                assert_eq!(needed(), [true; 3]);
            }
            assert_eq!(needed(), [false; 3]);

            // Other threads do not have the handler.
            let storage = shared(ThreadStorage::<0x4000>::new());
            let options = ThreadOptions::new("other", 16);
            let check = || assert_eq!(needed(), [false, true, true]);
            storage.spawn(&options, check).unwrap().join();
        }
        assert_eq!(needed(), [false, true, true]);

        set_enabled_auto_abort(false);
        assert_eq!(needed(), [false; 3]);
        assert_eq!(entry_type("nothing:/a"), Err(UNEXPECTED));
        set_enabled_auto_abort(true);

        set_default_result_handler(Some(|error| match error == COMMON {
            true => AbortSpecifier::Abort,
            false => AbortSpecifier::Return,
        }));
        assert_eq!(needed(), [true, false, false]);
        set_default_result_handler(None);
        set_result_handled_by_application(false);
        assert_eq!(needed(), [false, false, true]);
    });
}
