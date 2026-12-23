// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Location resolver.

crate::define_results! {
    module 8;

    PROGRAM_NOT_FOUND = 2;
    DATA_NOT_FOUND = 3;
    UNKNOWN_STORAGE_ID = 4;
    HTML_DOCUMENT_NOT_FOUND = 6;
    ADD_ON_CONTENT_NOT_FOUND = 7;
    CONTROL_NOT_FOUND = 8;
    LEGAL_INFORMATION_NOT_FOUND = 9;
    DEBUG_PROGRAM_NOT_FOUND = 10;
    TOO_MANY_REGISTERED_PATHS = 90;
    INVALID_PATH = 140;
}
