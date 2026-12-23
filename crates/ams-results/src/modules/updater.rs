// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Boot image updater.

crate::define_results! {
    module 158;

    BOOT_IMAGE_PACKAGE_NOT_FOUND = 2;
    INVALID_BOOT_IMAGE_PACKAGE = 3;
    TOO_SMALL_WORK_BUFFER = 4;
    NOT_ALIGNED_WORK_BUFFER = 5;
    NEEDS_REPAIR_BOOT_IMAGES = 6;
}
