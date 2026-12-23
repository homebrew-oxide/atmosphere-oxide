// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Time.

crate::define_results! {
    module 116;

    NOT_INITIALIZED = 0;
    NOT_COMPARABLE = 200;
    OVERFLOWED = 201;
    INVALID_ARGUMENT in 900..=919;
        INVALID_POINTER = 901;
}
