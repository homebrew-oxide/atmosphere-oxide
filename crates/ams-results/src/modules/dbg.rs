// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Debug.

crate::define_results! {
    module 183;

    CANNOT_DEBUG = 1;
    ALREADY_ATTACHED = 2;
    CANCELLED = 3;
}
