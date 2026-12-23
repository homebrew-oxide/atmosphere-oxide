// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Process manager.

crate::define_results! {
    module 15;

    PROCESS_NOT_FOUND = 1;
    ALREADY_STARTED = 2;
    NOT_TERMINATED = 3;
    DEBUG_HOOK_IN_USE = 4;
    APPLICATION_RUNNING = 5;
    INVALID_SIZE = 6;
    UNKNOWN7 = 7;
}
