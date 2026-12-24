// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::{ProgramId, ProgramLocation};
use ams_pgl::{LaunchFlags, ProgramLaunchProperty, SnapShotDumpType, cmif, tipc};
use ams_results::{Result, pgl};
use ams_sf::{InBuffer, Object, ObjectPool, OutMoveHandle};
use ams_svc_user::OwnedHandle;

use crate::launcher::{Launcher, MAX_SNAP_SHOT_ARGUMENT};
use crate::observer::Subscription;
use crate::system::System;

pub mod limits {
    /// How many clients `pgl` can have. The original has 6.
    #[doc(alias = "ShellMaxSessions")]
    pub const SHELL: usize = 8;
    /// The original has less since 12.0.0.
    #[doc(alias = "ObserverMaxSessions")]
    pub const OBSERVERS: usize = 24;
    pub const SESSIONS: usize = SHELL + OBSERVERS;
}

/// The service `pgl`.
#[doc(alias("ShellInterfaceCommon", "ShellInterfaceCmif", "ShellInterfaceTipc"))]
#[derive(Debug)]
pub struct ShellService<S: 'static> {
    pub launcher: &'static Launcher<S>,
    pub observers: &'static ObjectPool<Subscription, { limits::OBSERVERS }>,
    /// Makes a session with the server since 12.0.0.
    pub connect: fn(Object<dyn tipc::IEventObserver>) -> Result<OwnedHandle>,
}

/// Copies a text of a client. Longer ones than this are too long for every command.
fn start_of(text: InBuffer<'_>) -> [u8; MAX_SNAP_SHOT_ARGUMENT] {
    let mut start = [0; MAX_SNAP_SHOT_ARGUMENT];
    text.copy_to(&mut start);
    start
}

/// Commands that both protocols have.
macro_rules! commands {
    () => {
        fn launch_program(
            &self,
            location: ProgramLocation,
            pm_flags: u32,
            pgl_flags: LaunchFlags,
        ) -> Result<u64> {
            self.launcher.launch_program(location, pm_flags, pgl_flags)
        }

        fn terminate_process(&self, process_id: u64) -> Result {
            self.launcher.system().terminate_process(process_id)
        }

        fn launch_program_from_host(
            &self,
            content_path: InBuffer<'_>,
            pm_flags: u32,
        ) -> Result<u64> {
            self.launcher
                .launch_program_from_host(&start_of(content_path), pm_flags)
        }

        fn get_program_launch_property_from_host(
            &self,
            content_path: InBuffer<'_>,
        ) -> Result<ProgramLaunchProperty> {
            self.launcher
                .host_program_launch_property(&start_of(content_path))
        }

        fn get_running_application_process_id(&self) -> Result<u64> {
            self.launcher.running_application_process_id()
        }

        fn boost_system_memory_resource_limit(&self, size: u64) -> Result {
            self.launcher
                .system()
                .boost_system_memory_resource_limit(size)
        }

        fn is_running_process(&self, process_id: u64) -> Result<bool> {
            Ok(self.launcher.is_running_process(process_id))
        }

        fn enable_application_crash_report(&self, is_enabled: bool) -> Result {
            self.launcher.enable_application_crash_report(is_enabled);
            Ok(())
        }

        fn is_application_crash_report_enabled(&self) -> Result<bool> {
            Ok(self.launcher.is_application_crash_report_enabled())
        }

        fn enable_application_all_thread_dump_on_crash(&self, is_enabled: bool) -> Result {
            self.launcher
                .enable_application_all_thread_dump_on_crash(is_enabled);
            Ok(())
        }
    };
}

impl<S: System> cmif::IShellInterface for ShellService<S> {
    commands!();

    fn trigger_snap_shot_dumper(
        &self,
        dump_type: SnapShotDumpType,
        argument: InBuffer<'_>,
    ) -> Result {
        self.launcher
            .trigger_snap_shot_dumper(dump_type, &start_of(argument))
    }

    fn create_shell_event(&self) -> Result<Object<dyn cmif::IEventObserver>> {
        let subscription = self.launcher.subscribe()?;
        self.observers
            .insert(subscription)
            .ok_or(pgl::OUT_OF_MEMORY)
    }

    fn command_21(&self, _: u32, _: InBuffer<'_>, _: InBuffer<'_>) -> Result<u64> {
        Err(pgl::NOT_IMPLEMENTED)
    }
}

impl<S: System> tipc::IShellInterface for ShellService<S> {
    commands!();

    fn get_process_id(&self, program_id: ProgramId) -> Result<u64> {
        self.launcher.system().process_id(program_id)
    }

    fn create_shell_event(&self) -> Result<OutMoveHandle> {
        let subscription = self.launcher.subscribe()?;
        let observer = self
            .observers
            .insert(subscription)
            .ok_or(pgl::OUT_OF_MEMORY)?;
        (self.connect)(observer).map(OutMoveHandle::from)
    }

    fn enable_process_crash_report(&self, process_id: u64, is_enabled: bool) -> Result {
        self.launcher
            .enable_process_crash_report(process_id, is_enabled);
        Ok(())
    }
}
