// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Programs that write down what the launcher asks them for.

use std::boxed::Box;
use std::collections::{BTreeMap, VecDeque};
use std::format;
use std::string::String;
use std::sync::Arc;
use std::vec::Vec;

use ams_fs::FileSystem;
use ams_fs_mock::MockFileSystem;
use ams_ncm::Path;
use ams_ncm_types::{ProgramId, ProgramLocation, StorageId};
use ams_os::{ClearMode, KernelEvent, Mutex};
use ams_pm::{LaunchFlags, ProcessEvent, ProcessEventInfo};
use ams_results::{Result, fs, pm};

use crate::{Launcher, Setting, System};

pub const PROGRAM: ProgramLocation =
    ProgramLocation::new(ProgramId(0x10), StorageId::BUILT_IN_USER);

#[derive(Debug, Default)]
pub struct State {
    /// Every request that changes something.
    pub calls: Vec<String>,
    pub events: VecDeque<ProcessEventInfo>,
    pub settings: BTreeMap<&'static str, bool>,
    pub application: Option<u64>,
    pub last_process: u64,
    pub is_debug_mode: bool,
    pub shares_error_reports: bool,
    pub fails: bool,
    pub packages: BTreeMap<Vec<u8>, MockFileSystem>,
    pub content_metas: BTreeMap<Vec<u8>, Vec<u8>>,
}

#[derive(Debug, Default)]
pub struct Console(pub Mutex<State>);

impl Console {
    pub fn set(&self, setting: Setting, value: bool) {
        self.0.lock().settings.insert(setting.name().1, value);
    }

    /// Returns the requests since the last time.
    pub fn take_calls(&self) -> Vec<String> {
        core::mem::take(&mut self.0.lock().calls)
    }

    fn call(&self, call: String) -> Result {
        let mut state = self.0.lock();
        state.calls.push(call);
        match state.fails {
            true => Err(pm::PROCESS_NOT_FOUND),
            false => Ok(()),
        }
    }
}

impl System for Console {
    type HostResolver = ();

    fn launch_program(&self, location: ProgramLocation, flags: LaunchFlags) -> Result<u64> {
        let (id, storage_id) = (location.program_id.0, location.storage_id.0);
        self.call(format!("launch {id:x} {storage_id} {:x}", flags.bits()))?;
        let mut state = self.0.lock();
        state.last_process += 1;
        Ok(state.last_process)
    }

    fn terminate_process(&self, process_id: u64) -> Result {
        self.call(format!("terminate {process_id}"))
    }

    fn process_event(&self) -> Result<KernelEvent> {
        KernelEvent::create(ClearMode::Auto)
    }

    fn process_event_info(&self) -> Result<ProcessEventInfo> {
        let event = self.0.lock().events.pop_front();
        Ok(event.unwrap_or(ProcessEventInfo::new(ProcessEvent::NONE, 0)))
    }

    fn application_process_id(&self) -> Result<u64> {
        self.0.lock().application.ok_or(pm::PROCESS_NOT_FOUND)
    }

    fn process_id(&self, program_id: ProgramId) -> Result<u64> {
        Ok(program_id.0 + 1)
    }

    fn boost_system_memory_resource_limit(&self, size: u64) -> Result {
        self.call(format!("boost memory {size:x}"))
    }

    fn boost_application_thread_resource_limit(&self) -> Result {
        self.call("boost application threads".into())
    }

    fn boost_system_thread_resource_limit(&self) -> Result {
        self.call("boost system threads".into())
    }

    fn set_program_argument(&self, program_id: ProgramId, argument: &[u8]) -> Result {
        let argument = argument.escape_ascii();
        self.call(format!("argument {:x} {argument}", program_id.0))
    }

    fn setting(&self, setting: Setting) -> Option<bool> {
        self.0.lock().settings.get(setting.name().1).copied()
    }

    fn is_debug_mode_enabled(&self) -> bool {
        self.0.lock().is_debug_mode
    }

    fn may_share_error_reports(&self) -> bool {
        self.0.lock().shares_error_reports
    }

    fn open_package(&self, path: &Path) -> Result<Arc<dyn FileSystem>> {
        let package = self.0.lock().packages.get(path.as_bytes()).cloned();
        Ok(Arc::new(package.ok_or(fs::TARGET_NOT_FOUND)?))
    }

    fn read_content_meta(&self, path: &Path) -> Result<Vec<u8>> {
        let content_meta = self.0.lock().content_metas.get(path.as_bytes()).cloned();
        content_meta.ok_or(fs::TARGET_NOT_FOUND)
    }

    fn open_host_resolver(&self) -> Result<()> {
        self.call("open resolver".into())
    }

    fn redirect_host_program(&self, (): &(), program_id: ProgramId, path: &Path) -> Result {
        let path = path.as_bytes().escape_ascii();
        self.call(format!("redirect {:x} {path}", program_id.0))
    }
}

pub fn new_launcher(prepare: impl FnOnce(&Console)) -> &'static Launcher<Console> {
    let console = Console::default();
    prepare(&console);
    Box::leak(Box::new(Launcher::new(console)))
}

impl Launcher<Console> {
    /// Handles one event of a process.
    pub fn happens(&self, event: ProcessEvent, process_id: u64) {
        let info = ProcessEventInfo::new(event, process_id);
        self.system().0.lock().events.push_back(info);
        self.handle_events();
    }

    #[track_caller]
    pub fn expect_calls(&self, calls: &[&str]) {
        assert_eq!(self.system().take_calls(), calls);
    }
}
