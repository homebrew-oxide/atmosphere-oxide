// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use ams_ldr::PinId;
use ams_ncm_types::{ProgramId, ProgramLocation};
use ams_results::{Result, pm};
use ams_sm::OverrideStatus;
use ams_svc::{Handle, ProcessState};
use ams_svc_user::OwnedHandle;

/// The kernel has fewer processes. This leaves room for the ones that ended.
#[doc(alias = "MaxProcessCount")]
const MAX_PROCESSES: usize = 0x60;

bitflags::bitflags! {
    /// What others want to know about a process, and what they do not know yet.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Flags: u32 {
        const SIGNAL_ON_EXIT = 1 << 0;
        const EXCEPTION_OCCURRED = 1 << 1;
        const EXCEPTION_WAITING_ATTACH = 1 << 2;
        const SIGNAL_ON_DEBUG_EVENT = 1 << 3;
        const SUSPENDED_STATE_CHANGED = 1 << 4;
        const SUSPENDED = 1 << 5;
        const APPLICATION = 1 << 6;
        const SIGNAL_ON_START = 1 << 7;
        const STARTED_STATE_CHANGED = 1 << 8;
        const UNHANDLED_EXCEPTION = 1 << 9;
    }
}

#[doc(alias = "ProcessInfo")]
pub struct Process {
    pub id: u64,
    /// Nothing after the end of the process.
    pub handle: Option<OwnedHandle>,
    pub pin_id: PinId,
    pub location: ProgramLocation,
    pub override_status: OverrideStatus,
    pub state: ProcessState,
    pub flags: Flags,
}

impl Process {
    pub fn handle(&self) -> Handle {
        self.handle
            .as_ref()
            .map_or(Handle::INVALID, OwnedHandle::raw)
    }

    #[doc(alias = "HasStarted")]
    pub fn has_started(&self) -> bool {
        !matches!(
            self.state,
            ProcessState::CREATED | ProcessState::CREATED_ATTACHED
        )
    }

    /// Clears flags and returns whether they were set.
    pub fn take_flag(&mut self, flag: Flags) -> bool {
        let is_set = self.flags.contains(flag);
        self.flags.remove(flag);
        is_set
    }
}

/// The processes in the order in which they were created.
#[doc(alias = "ProcessList")]
pub struct Processes {
    pub living: Vec<Process>,
    /// The IDs of processes whose end nobody asked for yet. Only used since 5.0.0.
    #[doc(alias = "g_exit_list")]
    pub exited: VecDeque<u64>,
}

impl Processes {
    pub fn new() -> Self {
        Self {
            living: Vec::with_capacity(MAX_PROCESSES),
            exited: VecDeque::with_capacity(MAX_PROCESSES),
        }
    }

    #[doc(alias = "AllocateProcessInfo")]
    pub fn add(&mut self, process: Process) {
        let count = self.living.len() + self.exited.len();
        assert!(count < MAX_PROCESSES, "too many processes");
        self.living.push(process);
    }

    pub fn find(&mut self, id: u64) -> Result<&mut Process> {
        self.find_by(|process| process.id == id)
    }

    pub fn find_program(&mut self, program_id: ProgramId) -> Result<&mut Process> {
        self.find_by(|process| process.location.program_id == program_id)
    }

    pub fn find_application(&mut self) -> Result<&mut Process> {
        self.find_by(|process| process.flags.contains(Flags::APPLICATION))
    }

    fn find_by(&mut self, f: impl FnMut(&&mut Process) -> bool) -> Result<&mut Process> {
        self.living.iter_mut().find(f).ok_or(pm::PROCESS_NOT_FOUND)
    }

    pub fn remove(&mut self, id: u64) {
        self.living.retain(|process| process.id != id);
    }
}
