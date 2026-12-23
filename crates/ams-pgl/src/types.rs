// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::{ContentMetaType, ContentType, open_enums};
use ams_sf::values;
use bytemuck::{Pod, Zeroable};

bitflags::bitflags! {
    /// What to do when the program crashes.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct LaunchFlags: u8 {
        #[doc(alias = "LaunchFlags_EnableDetailedCrashReport")]
        const ENABLE_DETAILED_CRASH_REPORT = 1 << 0;
        #[doc(alias = "LaunchFlags_EnableCrashReportScreenShotForProduction")]
        const ENABLE_CRASH_REPORT_SCREEN_SHOT_FOR_PRODUCTION = 1 << 1;
        #[doc(alias = "LaunchFlags_EnableCrashReportScreenShotForDevelop")]
        const ENABLE_CRASH_REPORT_SCREEN_SHOT_FOR_DEVELOP = 1 << 2;
        const _ = !0;
    }
}

open_enums! {
    pub struct SnapShotDumpType(u32) {
        NONE = 0,
        AUTO = 1,
        FULL = 2,
    }
}

/// What a content on a computer says about the program in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ProgramLaunchProperty {
    pub id: u64,
    pub version: u32,
    pub content_type: ContentType,
    pub id_offset: u8,
    pub content_meta_type: ContentMetaType,
    reserved_0f: u8,
}

impl ProgramLaunchProperty {
    #[doc(alias = "Make")]
    pub const fn new(id: u64, version: u32, content_type: ContentType, id_offset: u8) -> Self {
        Self {
            id,
            version,
            content_type,
            id_offset,
            content_meta_type: ContentMetaType::UNKNOWN,
            reserved_0f: 0,
        }
    }
}

const _: () = assert!(size_of::<ProgramLaunchProperty>() == 0x10);

values!(LaunchFlags, ProgramLaunchProperty);
