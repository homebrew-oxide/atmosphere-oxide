// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Fatal error service.

crate::define_results! {
    module 163;

    ALLOCATION_FAILED = 1;
    NULL_GRAPHICS_BUFFER = 2;
    ALREADY_THROWN = 3;
    TOO_MANY_EVENTS = 4;
    IN_REPAIR_WITHOUT_VOL_HELD = 5;
    IN_REPAIR_WITHOUT_TIME_REVISER_CARTRIDGE = 6;
}
