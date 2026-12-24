// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Waits on a simulated thread. It shares the pool of buffers with all others in the program, so it
//! cannot run next to tests without a simulation.

mod common;

use ams_fs::FileSystem;
use ams_results::fs;
use ams_svc_user::simulation;
use common::{changed_save_data, contents, initialize_pool, path};

#[test]
fn a_commit_waits_for_locked_directories() {
    initialize_pool();
    simulation::run(|| {
        // The first rename fails ten times and works the last time.
        let (base, save, _, new) = changed_save_data();
        base.fail(0, 10, fs::TARGET_LOCKED);
        save.commit().unwrap();
        assert_eq!(contents(&*base.tree, path("/0")).unwrap(), new);

        // The copy starts again from its beginning.
        let (base, save, _, new) = changed_save_data();
        base.fail(9, 1, fs::TARGET_LOCKED);
        save.commit().unwrap();
        assert_eq!(contents(&*base.tree, path("/0")).unwrap(), new);

        let (base, save, _, _) = changed_save_data();
        base.fail(0, 11, fs::TARGET_LOCKED);
        assert_eq!(save.commit(), Err(fs::TARGET_LOCKED));
        assert_eq!(base.operation_count(), 11);
    });
}
