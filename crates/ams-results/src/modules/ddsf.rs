// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Device driver service framework.

crate::define_results! {
    module 30;

    OUT_OF_RESOURCE = 1;
    NOT_SUPPORTED = 2;
    INVALID_ARGUMENT = 3;
    PERMISSION_DENIED = 4;
    ACCESS_MODE_DENIED = 5;
    DEVICE_CODE_NOT_FOUND = 6;
}
