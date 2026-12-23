// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Key value database.

crate::define_results! {
    module 20;

    OUT_OF_KEY_RESOURCE = 1;
    KEY_NOT_FOUND = 2;
    ALLOCATION_FAILED = 4;
    INVALID_KEY_VALUE = 5;
    BUFFER_INSUFFICIENT = 6;
    INVALID_FILESYSTEM_STATE = 8;
    NOT_CREATED = 9;
}
