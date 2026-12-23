// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! OS debug library.

crate::define_results! {
    module 7;

    CANNOT_GET_THREAD_INFO = 1;
    UNSUPPORTED_THREAD_VERSION = 2;
}
