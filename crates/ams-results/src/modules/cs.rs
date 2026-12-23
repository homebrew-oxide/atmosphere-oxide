// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Command shell server.

crate::define_results! {
    module 204;

    UNKNOWN_COMMAND = 2;
    OUT_OF_RESOURCE = 4;
    NO_SOCKET = 7;
}
