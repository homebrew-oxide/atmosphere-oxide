// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fatal::{
    Architecture, CpuContext, HashedTraceContext, IPrivateService, IService, Policy,
    STACK_TRACE_DEPTH_MAX,
};
use ams_ncm_types::{ProgramId, SystemProgramId};
use ams_os::{Mutex, current_process_id, target_firmware};
use ams_results::{Result, err, fatal};
use ams_sf::{ClientProcessId, InStruct, MapAlias, OutCopyHandle, OutStruct, TargetFirmware};

use crate::{Config, Crash, Events, Incident, debug};

/// What the service needs from the rest of the program.
pub trait System: Send + Sync + 'static {
    /// Returns the program of a process.
    fn program_id(&self, process_id: u64) -> Result<ProgramId>;

    fn config(&self) -> Config;

    /// Starts the tasks that write a report, show the crash and wait for the user.
    #[doc(alias = "RunTasks")]
    fn start_tasks(&self, incident: Incident);
}

/// The services `fatal:u` and `fatal:p`.
#[doc(alias = "ServiceContext")]
#[derive(Debug)]
pub struct Service<S> {
    system: S,
    events: Events,
    crash: Mutex<Option<Crash>>,
}

impl<S: System> Service<S> {
    pub fn new(system: S) -> Self {
        Self {
            system,
            events: Events::create(),
            crash: Mutex::new(None),
        }
    }

    pub fn system(&self) -> &S {
        &self.system
    }

    /// Reports an error of this program.
    #[doc(alias = "ThrowFatalForSelf")]
    pub fn throw_own(&self, error: Result) -> Result {
        let context = CpuContext::default();
        let policy = Policy::ERROR_SCREEN;
        self.throw(
            error,
            current_process_id(),
            ProgramId::INVALID,
            policy,
            context,
        )
    }

    #[doc(alias = "ThrowFatalWithAllContext")]
    fn throw(
        &self,
        error: Result,
        process_id: u64,
        program_id: ProgramId,
        policy: Policy,
        mut cpu_context: CpuContext,
    ) -> Result {
        // A crash that only goes into a report does not stop the console.
        if policy == Policy::ERROR_REPORT {
            return Ok(());
        }

        let mut current = self.crash.lock();
        if current.is_some() {
            return Err(fatal::ALREADY_THROWN);
        }

        // Upstream takes the larger number here, so shorter traces end with zeros.
        let depth = STACK_TRACE_DEPTH_MAX as u32;
        match cpu_context.architecture {
            Architecture::AARCH64 => cpu_context.aarch64_mut().stack_trace_size = depth,
            _ => cpu_context.aarch32_mut().stack_trace_size = depth,
        }

        let shown_error = error.err().unwrap_or(err::SYSTEM_PROGRAM_ABORT);
        let mut crash = Crash::new(shown_error, policy, cpu_context);
        crash.reporter = match program_id {
            ProgramId::INVALID => self.system.program_id(process_id).unwrap_or(program_id),
            _ => program_id,
        };
        crash.is_creport = crash.reporter == SystemProgramId::CREPORT.into();

        if crash.is_creport {
            crash.program_id = match cpu_context.architecture {
                Architecture::AARCH64 => cpu_context.aarch64().program_id(),
                _ => cpu_context.aarch32().program_id(),
            };
        } else {
            crash.program_id = crash.reporter;
            if target_firmware() >= TargetFirmware::V2_0_0 {
                debug::collect(&mut crash, error, process_id);
            }
        }

        assert!(
            matches!(
                policy,
                Policy::ERROR_REPORT_AND_ERROR_SCREEN | Policy::ERROR_SCREEN
            ),
            "unknown {policy:?}"
        );
        *current = Some(crash.clone());
        self.events.signal();

        let config = self.system.config();
        if config.shows_crashes {
            self.system.start_tasks(Incident::new(crash, config));
        }
        Ok(())
    }
}

impl<S: System> IService for Service<S> {
    fn throw_fatal(&self, error: Result, client: ClientProcessId) -> Result {
        self.throw_fatal_with_policy(error, client, Policy::ERROR_REPORT_AND_ERROR_SCREEN)
    }

    fn throw_fatal_with_policy(
        &self,
        error: Result,
        client: ClientProcessId,
        policy: Policy,
    ) -> Result {
        let context = CpuContext::default();
        self.throw(error, client.0, ProgramId::INVALID, policy, context)
    }

    fn throw_fatal_with_cpu_context(
        &self,
        error: Result,
        client: ClientProcessId,
        policy: Policy,
        context: InStruct<'_, CpuContext, MapAlias>,
    ) -> Result {
        self.throw(error, client.0, ProgramId::INVALID, policy, context.read())
    }

    fn throw_fatal_with_hashed_trace_context(
        &self,
        error: Result,
        client: ClientProcessId,
        program_id: ProgramId,
        _context: HashedTraceContext,
    ) -> Result {
        let context = CpuContext::default();
        self.throw(error, client.0, program_id, Policy::ERROR_SCREEN, context)
    }
}

impl<S: System> IPrivateService for Service<S> {
    fn fatal_event(&self) -> Result<OutCopyHandle> {
        self.events.take().map(OutCopyHandle::Kept)
    }

    fn fatal_context(
        &self,
        mut context: OutStruct<'_, CpuContext, MapAlias>,
    ) -> Result<(Result, ProgramId, Policy)> {
        let crash = self.crash.lock();
        let Some(crash) = &*crash else {
            context.write(&CpuContext::default());
            return Ok((Ok(()), ProgramId::INVALID, Policy::default()));
        };
        context.write(&crash.cpu_context);
        Ok((Err(crash.error), crash.reporter, crash.policy))
    }
}
