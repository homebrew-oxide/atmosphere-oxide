// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Device driver.

crate::define_results! {
    module 6;

    END_OF_QUERY = 1;
    INVALID_CURRENT_MEMORY = 2;
    NOT_SINGLE_REGION = 3;
    INVALID_MEMORY_STATE = 4;
    OUT_OF_MEMORY = 5;
    OUT_OF_RESOURCE = 6;
    NOT_SUPPORTED = 7;
    INVALID_HANDLE = 8;
    INTERNAL_ERROR = 1023;
}
