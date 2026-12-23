// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Program launcher.

crate::define_results! {
    module 228;

    NOT_IMPLEMENTED = 1;
    NOT_AVAILABLE = 2;
    APPLICATION_NOT_RUNNING = 3;
    BUFFER_NOT_ENOUGH = 4;
    APPLICATION_CONTENT_NOT_FOUND = 5;
    CONTENT_META_NOT_FOUND = 6;
    OUT_OF_MEMORY = 7;
}
