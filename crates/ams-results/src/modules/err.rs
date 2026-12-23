// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Error applet.

crate::define_results! {
    module 162;

    APPLICATION_ABORT = 1;
    SYSTEM_PROGRAM_ABORT = 2;
    FORCED_SHUTDOWN_DETECTED = 4;
}
