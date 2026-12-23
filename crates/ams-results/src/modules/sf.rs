// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Service framework.

crate::define_results! {
    module 10;

    NOT_SUPPORTED = 1;
    PRECONDITION_VIOLATION = 3;
    REQUEST_DEFERRED in 811..=819;
        REQUEST_DEFERRED_BY_USER = 812;
}

pub mod hipc;

pub mod cmif {
    crate::define_results! {
        module 10;

        INVALID_HEADER_SIZE = 202;
        INVALID_IN_HEADER = 211;
        UNKNOWN_COMMAND_ID = 221;
        INVALID_OUT_RAW_SIZE = 232;
        INVALID_NUM_IN_OBJECTS = 235;
        INVALID_NUM_OUT_OBJECTS = 236;
        INVALID_IN_OBJECT = 239;
        TARGET_NOT_FOUND = 261;
        OUT_OF_DOMAIN_ENTRIES = 301;
    }
}

pub mod internal {
    crate::define_results! {
        module 10;

        REQUEST_CONTEXT_CHANGED in 800..=899;
            REQUEST_INVALIDATED in 801..=809;
                REQUEST_INVALIDATED_BY_USER = 802;
    }
}
