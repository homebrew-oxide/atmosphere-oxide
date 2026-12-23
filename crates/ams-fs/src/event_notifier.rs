// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_os::{ClearMode, SystemEvent};
use ams_results::Result;

/// Tells when something happens, for example when a card goes in or out.
#[doc(alias = "IEventNotifier")]
pub trait EventNotifier: Send + Sync {
    /// Returns the event that gets signaled.
    fn bind_event(&self, clear_mode: ClearMode) -> Result<SystemEvent>;
}
