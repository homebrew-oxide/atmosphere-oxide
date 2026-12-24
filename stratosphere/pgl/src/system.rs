// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the launcher needs from others.

use alloc::sync::Arc;
use alloc::vec::Vec;

use ams_fs::FileSystem;
use ams_ncm::Path;
use ams_ncm_types::{ProgramId, ProgramLocation};
use ams_os::KernelEvent;
use ams_pm::{LaunchFlags, ProcessEventInfo};
use ams_results::Result;

/// The settings for developers that the launcher reads. All of them are switches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    ApplicationExtraThread,
    SystemExtraThread,
    JitDebug,
    CrashScreenShot,
    OutputAllLog,
    AutoDump,
    FullDump,
}

impl Setting {
    /// Returns the group of the setting and its key.
    pub const fn name(self) -> (&'static str, &'static str) {
        match self {
            Self::ApplicationExtraThread => (
                "application_extra_thread",
                "enable_application_extra_thread",
            ),
            Self::SystemExtraThread => ("application_extra_thread", "enable_system_extra_thread"),
            Self::JitDebug => ("jit_debug", "enable_jit_debug"),
            Self::CrashScreenShot => ("creport", "crash_screen_shot"),
            Self::OutputAllLog => ("snap_shot_dump", "output_all_log"),
            Self::AutoDump => ("snap_shot_dump", "auto_dump"),
            Self::FullDump => ("snap_shot_dump", "full_dump"),
        }
    }
}

/// The programs that the launcher uses.
pub trait System: Send + Sync {
    /// A session that decides where programs on a computer are.
    type HostResolver;

    fn launch_program(&self, location: ProgramLocation, flags: LaunchFlags) -> Result<u64>;

    fn terminate_process(&self, process_id: u64) -> Result;

    /// Returns the event that is signaled for each [`Self::process_event_info`].
    fn process_event(&self) -> Result<KernelEvent>;

    fn process_event_info(&self) -> Result<ProcessEventInfo>;

    fn application_process_id(&self) -> Result<u64>;

    fn process_id(&self, program_id: ProgramId) -> Result<u64>;

    fn boost_system_memory_resource_limit(&self, size: u64) -> Result;

    fn boost_application_thread_resource_limit(&self) -> Result;

    fn boost_system_thread_resource_limit(&self) -> Result;

    /// Sets what a program gets with its next start.
    fn set_program_argument(&self, program_id: ProgramId, argument: &[u8]) -> Result;

    /// Returns nothing when the setting is not a single byte.
    fn setting(&self, setting: Setting) -> Option<bool>;

    fn is_debug_mode_enabled(&self) -> bool;

    /// Returns whether the owner of the console lets it send error reports.
    fn may_share_error_reports(&self) -> bool;

    /// Opens a package with contents. `path` is one that services understand.
    fn open_package(&self, path: &Path) -> Result<Arc<dyn FileSystem>>;

    /// Reads the content meta in the content at a path, without extended data and digest.
    fn read_content_meta(&self, path: &Path) -> Result<Vec<u8>>;

    fn open_host_resolver(&self) -> Result<Self::HostResolver>;

    /// Lets the program with an ID be the one at a path.
    fn redirect_host_program(
        &self,
        resolver: &Self::HostResolver,
        program_id: ProgramId,
        path: &Path,
    ) -> Result;
}
