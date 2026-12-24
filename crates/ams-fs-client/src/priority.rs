// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How important the file accesses of a thread are to the service.

use core::fmt::Write;

use ams_os::thread::{Thread, current};
use ams_os::{abort_with, expect_success};
use ams_results::{Result, fs};

use crate::access_log::{self, Call, Target, no_details};

/// The part of the inline context that has the priority.
#[doc(alias = "TlsIoPriorityMask")]
const PRIORITY_MASK: u32 = 0x7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    Realtime,
    Normal,
    Low,
}

/// [`Priority`] with one more level that is only for the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PriorityRaw {
    Realtime,
    Normal,
    Low,
    Background,
}

impl From<Priority> for PriorityRaw {
    #[doc(alias = "ConvertPriorityToPriorityRaw")]
    fn from(priority: Priority) -> Self {
        match priority {
            Priority::Realtime => Self::Realtime,
            Priority::Normal => Self::Normal,
            Priority::Low => Self::Low,
        }
    }
}

impl From<PriorityRaw> for Priority {
    #[doc(alias = "ConvertPriorityRawToPriority")]
    fn from(priority: PriorityRaw) -> Self {
        match priority {
            PriorityRaw::Realtime => Self::Realtime,
            PriorityRaw::Normal => Self::Normal,
            PriorityRaw::Low | PriorityRaw::Background => Self::Low,
        }
    }
}

impl PriorityRaw {
    #[doc(alias = "ConvertFsPriorityToTlsIoPriority")]
    const fn to_inline_context(self) -> u32 {
        match self {
            Self::Normal => 0,
            Self::Realtime => 1,
            Self::Low => 2,
            Self::Background => 3,
        }
    }

    #[doc(alias = "ConvertTlsIoPriorityToFsPriority")]
    const fn from_inline_context(context: u32) -> Result<Self> {
        Ok(match context & PRIORITY_MASK {
            0 => Self::Normal,
            1 => Self::Realtime,
            2 => Self::Low,
            3 => Self::Background,
            _ => return Err(fs::INVALID_ARGUMENT.error()),
        })
    }
}

fn read(thread: &Thread) -> Result<PriorityRaw> {
    PriorityRaw::from_inline_context(thread.ipc_inline_context())
}

fn write(thread: &Thread, priority: PriorityRaw) {
    let others = thread.ipc_inline_context() & !PRIORITY_MASK;
    thread.set_ipc_inline_context(others | priority.to_inline_context());
}

/// Returns the priority of the current thread without a line in the access log.
#[doc(alias = "GetPriorityRawOnCurrentThreadInternal")]
pub(crate) fn current_for_log() -> PriorityRaw {
    expect_success(read(current()))
}

macro_rules! priority_functions {
    ($type:ty, $get:ident, $get_name:literal, $set:ident, $set_name:literal, $get_current:ident,
     $get_current_name:literal, $set_current:ident, $set_current_name:literal) => {
        #[doc(alias = $get_current_name)]
        pub fn $get_current() -> $type {
            let call = Call::new($get_current_name, access_log::is_enabled(Target::ALL));
            match call.run(|| read(current()), no_details) {
                Ok(priority) => priority.into(),
                Err(error) => abort_with(error),
            }
        }

        #[doc(alias = $get_name)]
        pub fn $get(thread: &Thread) -> $type {
            let call = Call::new($get_name, access_log::is_enabled(Target::ALL));
            let result = call.run(
                || read(thread),
                |f, _| write!(f, ", thread_id: {}", thread.id()),
            );
            match result {
                Ok(priority) => priority.into(),
                Err(error) => abort_with(error),
            }
        }

        pub fn $set_current(priority: $type) {
            let call = Call::new($set_current_name, access_log::is_enabled(Target::ALL));
            let _ = call.run(|| Ok(write(current(), priority.into())), no_details);
        }

        pub fn $set(thread: &Thread, priority: $type) {
            let call = Call::new($set_name, access_log::is_enabled(Target::ALL));
            let _ = call.run(
                || Ok(write(thread, priority.into())),
                |f, _| write!(f, ", thread_id: {}", thread.id()),
            );
        }
    };
}

priority_functions!(
    Priority,
    priority,
    "GetPriority",
    set_priority,
    "SetPriority",
    priority_on_current_thread,
    "GetPriorityOnCurrentThread",
    set_priority_on_current_thread,
    "SetPriorityOnCurrentThread"
);
priority_functions!(
    PriorityRaw,
    priority_raw,
    "GetPriorityRaw",
    set_priority_raw,
    "SetPriorityRaw",
    priority_raw_on_current_thread,
    "GetPriorityRawOnCurrentThread",
    set_priority_raw_on_current_thread,
    "SetPriorityRawOnCurrentThread"
);
