// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_test_harness::case;

use crate::util::do_with_thread_pinning;

pub fn run() {
    case(
        "Setting a thread's disable count will cause it to become pinned.",
        || do_with_thread_pinning(|| {}),
    );
}
