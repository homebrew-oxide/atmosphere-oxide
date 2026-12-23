// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Relocatable object.

crate::define_results! {
    module 22;

    RO_ERROR = 1..=1023;
        OUT_OF_ADDRESS_SPACE = 2;
        ALREADY_LOADED = 3;
        INVALID_NRO = 4;
        NOT_FOUND = 5;
        INVALID_NRR = 6;
        TOO_MANY_NRO = 7;
        TOO_MANY_NRR = 8;
        NOT_AUTHORIZED = 9;
        INVALID_NRR_KIND = 10;
        INVALID_BSS_SIZE = 11;
        NOT_IMPLEMENTED = 1022;
        INTERNAL_ERROR = 1023;
    INVALID_ADDRESS = 1025;
    INVALID_SIZE = 1026;
    INVALID_CURRENT_MEMORY = 1027;
    NOT_LOADED = 1028;
    NOT_REGISTERED = 1029;
    INVALID_SESSION = 1030;
    INVALID_PROCESS = 1031;
}
