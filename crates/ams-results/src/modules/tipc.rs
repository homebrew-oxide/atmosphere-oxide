// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Tiny inter-process communication.

crate::define_results! {
    module 35;

    INVALID_METHOD = 10;
    INVALID_MESSAGE_FORMAT = 15;
    REQUEST_DEFERRED = 100;
    SESSION_CLOSED = 101;
}
