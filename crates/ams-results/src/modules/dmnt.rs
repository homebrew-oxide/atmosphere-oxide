// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Debug monitor.

crate::define_results! {
    module 13;

    UNKNOWN = 1;
    DEBUGGING_DISABLED = 2;
}

pub mod cheat {
    crate::define_results! {
        module 13;

        CHEAT_ERROR in 6500..=6599;
            CHEAT_NOT_ATTACHED = 6500;
            CHEAT_NULL_BUFFER = 6501;
            CHEAT_INVALID_BUFFER = 6502;
            CHEAT_UNKNOWN_ID = 6503;
            CHEAT_OUT_OF_RESOURCE = 6504;
            CHEAT_INVALID = 6505;
            CHEAT_CANNOT_DISABLE = 6506;
        FROZEN_ADDRESS_ERROR in 6600..=6699;
            FROZEN_ADDRESS_INVALID_WIDTH = 6600;
            FROZEN_ADDRESS_ALREADY_EXISTS = 6601;
            FROZEN_ADDRESS_NOT_FOUND = 6602;
            FROZEN_ADDRESS_OUT_OF_RESOURCE = 6603;
        VIRTUAL_MACHINE_ERROR in 6700..=6799;
            VIRTUAL_MACHINE_INVALID_CONDITION_DEPTH = 6700;
    }
}
