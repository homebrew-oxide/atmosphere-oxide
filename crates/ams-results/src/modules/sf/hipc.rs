// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Horizon inter-process communication.

crate::define_results! {
    module 11;

    OUT_OF_RESOURCE in 100..=299;
        OUT_OF_SESSION_MEMORY = 102;
        OUT_OF_SESSIONS = 131..=139;
        POINTER_BUFFER_TOO_SMALL = 141;
        OUT_OF_DOMAINS = 200;
    COMMUNICATION_ERROR in 300..=349;
        SESSION_CLOSED = 301;
    INVALID_REQUEST_SIZE = 402;
    UNKNOWN_COMMAND_TYPE = 403;
    INVALID_CMIF_REQUEST = 420;
    TARGET_NOT_DOMAIN = 491;
    DOMAIN_OBJECT_NOT_FOUND = 492;
}
