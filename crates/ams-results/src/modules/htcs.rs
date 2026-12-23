// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Host sockets over HTC.

crate::define_results! {
    module 4;

    INVALID_HANDLE = 9;
    INVALID_ARGUMENT = 2001;
    INVALID_SERVER_HANDLE = 2003;
    INVALID_SIZE = 2014;
    CANCELLED = 2021;
    COMPLETED = 2023;
    INVALID_TASK = 2103;
}
