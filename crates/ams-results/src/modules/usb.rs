// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! USB.

crate::define_results! {
    module 140;

    NOT_INITIALIZED = 0;
    ALREADY_INITIALIZED = 1;
    INVALID_PARAMETER = 100..=199;
        ALIGNMENT_ERROR = 103;
    OPERATION_DENIED = 201;
    MEM_ALLOC_FAILURE = 202;
    RESOURCE_BUSY = 206;
    INTERNAL_STATE_ERROR = 207;
    TRANSACTION_ERROR = 401;
    INTERRUPTED = 409;
}
