// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! GPIO.

crate::define_results! {
    module 102;

    ALREADY_BOUND = 1;
    ALREADY_OPEN = 2;
    DEVICE_NOT_FOUND = 3;
    INVALID_ARGUMENT = 4;
    NOT_OPEN = 6;
}
