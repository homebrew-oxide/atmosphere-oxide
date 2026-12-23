// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! I2C.

crate::define_results! {
    module 101;

    NO_ACK = 1;
    BUS_BUSY = 2;
    COMMAND_LIST_FULL = 3;
    UNKNOWN_DEVICE = 5;
    TIMEOUT = 253;
}
