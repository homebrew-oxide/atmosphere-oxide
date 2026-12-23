// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Host target communication.

crate::define_results! {
    module 18;

    CONNECTION_FAILURE = 1;
    NOT_FOUND = 2;
    NOT_ENOUGH_BUFFER = 3;
    CANCELLED = 101;
    UNKNOWN = 1023;
    UNKNOWN2001 = 2001;
    INVALID_TASK_ID = 2003;
    INVALID_SIZE = 2011;
    TASK_CANCELLED = 2021;
    TASK_NOT_COMPLETED = 2022;
    TASK_QUEUE_NOT_AVAILABLE = 2033;
    UNKNOWN2101 = 2101;
    OUT_OF_RPC_TASK = 2102;
    INVALID_CATEGORY = 2123;
}
