// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Power control.

crate::define_results! {
    module 198;

    NOT_SUPPORTED = 1;
    INVALID_ARGUMENT = 2;
    NOT_AVAILABLE = 3;
    CALIBRATION_DATA_CRC_ERROR = 101;
}
