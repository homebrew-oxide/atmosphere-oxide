// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Recent errors that the system may tell the user about.

use bytemuck::Zeroable;

use crate::platform::copy_text;
use crate::{
    ERROR_CODE_SIZE, NotifiableErrorCodeReportEntry, NotifiableErrorCodesData, PROGRAM_ID_SIZE,
    ReportType, SystemInfo,
};

const MAX_ENTRIES_PER_TYPE: usize = 25;

/// What a report says about its error.
pub(crate) struct NotifiableError<'a> {
    pub error_code: &'a [u8],
    pub program_id: &'a [u8],
    pub is_system_abort: bool,
    pub is_application_abort: bool,
}

#[derive(Clone, Copy)]
struct List {
    count: usize,
    entries: [NotifiableErrorCodeReportEntry; MAX_ENTRIES_PER_TYPE],
}

/// The last errors by [`ReportType`].
#[doc(alias = "NotifiableErrorCodeReport")]
pub(crate) struct NotifiableErrorCodes([List; ReportType::COUNT]);

impl NotifiableErrorCodes {
    pub const fn new() -> Self {
        const EMPTY: NotifiableErrorCodeReportEntry = NotifiableErrorCodeReportEntry {
            error_code: [0; ERROR_CODE_SIZE],
            program_id: [0; PROGRAM_ID_SIZE],
            is_visible: 0,
            is_system_abort: 0,
            is_application_abort: 0,
        };
        Self(
            [List {
                count: 0,
                entries: [EMPTY; MAX_ENTRIES_PER_TYPE],
            }; ReportType::COUNT],
        )
    }

    /// Adds an error, and forgets the oldest one if there are too many.
    #[doc(alias = "PushEntry")]
    pub fn push(&mut self, report_type: ReportType, error: &NotifiableError<'_>) {
        let Some(index) = report_type.index() else {
            return;
        };
        let list = &mut self.0[index];
        if list.count == MAX_ENTRIES_PER_TYPE {
            list.entries.copy_within(1.., 0);
            list.count -= 1;
        }
        let entry = &mut list.entries[list.count];
        copy_text(&mut entry.error_code, error.error_code);
        copy_text(&mut entry.program_id, error.program_id);
        entry.is_visible = (report_type == ReportType::VISIBLE).into();
        entry.is_system_abort = error.is_system_abort.into();
        entry.is_application_abort = error.is_application_abort.into();
        list.count += 1;
    }

    /// Returns all errors and forgets them.
    #[doc(alias = "PopNotifiableErrorCodes")]
    pub fn take(&mut self, system_info: &SystemInfo) -> NotifiableErrorCodesData {
        let mut data = NotifiableErrorCodesData::zeroed();
        system_info.describe(&mut data);
        let mut count = 0;
        for list in &mut self.0 {
            let entries = &list.entries[..list.count];
            data.entries[count..][..entries.len()].copy_from_slice(entries);
            count += entries.len();
            list.count = 0;
        }
        data.entry_count = count as u32;
        data
    }

    pub fn clear(&mut self) {
        for list in &mut self.0 {
            list.count = 0;
        }
    }
}
