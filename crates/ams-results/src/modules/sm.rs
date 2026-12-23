// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Service manager.

crate::define_results! {
    module 21;

    OUT_OF_PROCESSES = 1;
    INVALID_CLIENT = 2;
    OUT_OF_SESSIONS = 3;
    ALREADY_REGISTERED = 4;
    OUT_OF_SERVICES = 5;
    INVALID_SERVICE_NAME = 6;
    NOT_REGISTERED = 7;
    NOT_ALLOWED = 8;
    TOO_LARGE_ACCESS_CONTROL = 9;
}

pub mod mitm {
    crate::define_results! {
        module 21;

        SHOULD_FORWARD_TO_SESSION = 1000;
        PROCESS_NOT_ASSOCIATED = 1100;
    }
}
