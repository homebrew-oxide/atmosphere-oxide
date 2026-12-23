// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// The interfaces before 12.0.0.
pub mod cmif {
    use ams_ncm_types::ProgramLocation;
    use ams_pm::ProcessEventInfo;
    use ams_sf::{InBuffer, Object, OutCopyHandle, Result, interface};

    use crate::{LaunchFlags, ProgramLaunchProperty, SnapShotDumpType};

    interface! {
        /// Tells about events of processes.
        pub trait IEventObserver(0) => EventObserverClient {
            [0] fn get_shell_event(&self) -> Result<OutCopyHandle>;
            [1] fn get_shell_event_info(&self) -> Result<ProcessEventInfo>;
        }
    }

    interface! {
        /// `pgl`
        pub trait IShellInterface(0) => ShellInterfaceClient {
            [0] fn launch_program(
                &self,
                location: ProgramLocation,
                pm_flags: u32,
                pgl_flags: LaunchFlags,
            ) -> Result<u64>;
            [1] fn terminate_process(&self, process_id: u64) -> Result;
            [2] fn launch_program_from_host(&self, content_path: InBuffer<'_>, pm_flags: u32)
                -> Result<u64>;
            [4] fn get_program_launch_property_from_host(&self, content_path: InBuffer<'_>)
                -> Result<ProgramLaunchProperty>;
            [5] fn get_running_application_process_id(&self) -> Result<u64>;
            [6] fn boost_system_memory_resource_limit(&self, size: u64) -> Result;
            [7] fn is_running_process(&self, process_id: u64) -> Result<bool>;
            [8] fn enable_application_crash_report(&self, is_enabled: bool) -> Result;
            [9] fn is_application_crash_report_enabled(&self) -> Result<bool>;
            [10] fn enable_application_all_thread_dump_on_crash(&self, is_enabled: bool) -> Result;
            [12, V10_0_0..] fn trigger_snap_shot_dumper(
                &self,
                dump_type: SnapShotDumpType,
                argument: InBuffer<'_>,
            ) -> Result;
            [20] fn create_shell_event(&self) -> Result<Object<dyn IEventObserver>>;
            #[doc(alias = "Command21NotImplemented")]
            [21, V11_0_0..] fn command_21(
                &self,
                input: u32,
                first: InBuffer<'_>,
                second: InBuffer<'_>,
            ) -> Result<u64>;
        }
    }
}

/// The interfaces since 12.0.0.
pub mod tipc {
    use ams_ncm_types::{ProgramId, ProgramLocation};
    use ams_pm::ProcessEventInfo;
    use ams_sf::{InBuffer, OutCopyHandle, OutMoveHandle, Result, tipc_interface};

    use crate::{LaunchFlags, ProgramLaunchProperty};

    tipc_interface! {
        /// Tells about events of processes.
        pub trait IEventObserver => EventObserverClient {
            [0] fn get_shell_event(&self) -> Result<OutCopyHandle>;
            [1] fn get_shell_event_info(&self) -> Result<ProcessEventInfo>;
        }
    }

    tipc_interface! {
        /// `pgl`
        pub trait IShellInterface => ShellInterfaceClient {
            [0] fn launch_program(
                &self,
                location: ProgramLocation,
                pm_flags: u32,
                pgl_flags: LaunchFlags,
            ) -> Result<u64>;
            [1] fn terminate_process(&self, process_id: u64) -> Result;
            [2] fn launch_program_from_host(&self, content_path: InBuffer<'_>, pm_flags: u32)
                -> Result<u64>;
            [4] fn get_program_launch_property_from_host(&self, content_path: InBuffer<'_>)
                -> Result<ProgramLaunchProperty>;
            [5] fn get_running_application_process_id(&self) -> Result<u64>;
            [6] fn boost_system_memory_resource_limit(&self, size: u64) -> Result;
            [7] fn is_running_process(&self, process_id: u64) -> Result<bool>;
            [8] fn enable_application_crash_report(&self, is_enabled: bool) -> Result;
            [9] fn is_application_crash_report_enabled(&self) -> Result<bool>;
            [10] fn enable_application_all_thread_dump_on_crash(&self, is_enabled: bool) -> Result;
            [11, V19_0_0..] fn get_process_id(&self, program_id: ProgramId) -> Result<u64>;
            /// Returns a session of [`IEventObserver`].
            [20] fn create_shell_event(&self) -> Result<OutMoveHandle>;
            #[doc(alias = "EnableApplicationCrashReport2")]
            [31, V23_0_0..] fn enable_process_crash_report(
                &self,
                process_id: u64,
                is_enabled: bool,
            ) -> Result;
        }
    }
}
