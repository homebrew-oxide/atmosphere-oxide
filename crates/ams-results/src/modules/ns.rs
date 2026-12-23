// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Application manager.

crate::define_results! {
    module 16;

    CANCELED = 90;
    OUT_OF_MAX_RUNNING_TASK = 110;
    CARD_UPDATE_NOT_SETUP = 270;
    CARD_UPDATE_NOT_PREPARED = 280;
    CARD_UPDATE_ALREADY_SETUP = 290;
    PREPARE_CARD_UPDATE_ALREADY_REQUESTED = 460;
}
