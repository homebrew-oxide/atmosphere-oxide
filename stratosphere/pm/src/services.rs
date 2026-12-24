// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use ams_ncm_types::{ProgramId, ProgramLocation};
use ams_pm::{
    BootMode, IBootModeInterface, IDebugMonitorInterface, IDeprecatedDebugMonitorInterface,
    IDeprecatedShellInterface, IInformationInterface, IShellInterface, LaunchFlags,
    ProcessEventInfo, ResourceLimitGroup, ResourceLimitValue,
};
use ams_results::{Result, pm};
use ams_sf::{OutArray, OutBuffer, OutCopyHandle};
use ams_sm::OverrideStatus;
use ams_svc::LimitableResource;

use crate::manager::ProcessManager;
use crate::system::{Kernel, Services};

/// How many clients each service can have.
pub mod limits {
    /// The original has 3.
    #[doc(alias = "ShellMaxSessions")]
    pub const SHELL: usize = 8;
    #[doc(alias = "DebugMonitorMaxSessions")]
    pub const DEBUG_MONITOR: usize = 16;
    /// The original has 4.
    #[doc(alias = "BootModeMaxSessions")]
    pub const BOOT_MODE: usize = 8;
    #[doc(alias = "InformationMaxSessions")]
    pub const INFORMATION: usize = 16;
    /// All of them together.
    #[doc(alias = "MaxSessions")]
    pub const SESSIONS: usize = SHELL + DEBUG_MONITOR + BOOT_MODE + INFORMATION;
}

/// The services `pm:shell`, `pm:dmnt` and `pm:info`.
#[doc(alias("ShellService", "DebugMonitorService", "InformationService"))]
#[derive(Debug)]
pub struct Service<K: 'static, S: 'static>(pub &'static ProcessManager<K, S>);

/// Commands that both versions of an interface have.
macro_rules! shell_commands {
    () => {
        fn launch_program(&self, location: ProgramLocation, flags: u32) -> Result<u64> {
            self.0
                .launch_program(location, LaunchFlags::from_value(flags))
        }

        fn terminate_process(&self, process_id: u64) -> Result {
            self.0.terminate_process(process_id)
        }

        fn terminate_program(&self, program_id: ProgramId) -> Result {
            self.0.terminate_program(program_id)
        }

        fn get_process_event_handle(&self) -> Result<OutCopyHandle> {
            Ok(OutCopyHandle::Kept(self.0.process_event()))
        }

        fn get_process_event_info(&self) -> Result<ProcessEventInfo> {
            Ok(self.0.process_event_info())
        }

        fn notify_boot_finished(&self) {
            self.0.notify_boot_finished();
        }

        fn get_application_process_id_for_shell(&self) -> Result<u64> {
            self.0.application_process_id()
        }

        fn boost_system_memory_resource_limit(&self, size: u64) -> Result {
            self.0.boost_system_memory_resource_limit(size)
        }

        fn boost_system_thread_resource_limit(&self) -> Result {
            self.0.boost_system_thread_resource_limit()
        }

        fn get_process_id(&self, program_id: ProgramId) -> Result<u64> {
            self.0.process_id(program_id)
        }
    };
}

impl<K: Kernel + Send, S: Services + Send> IShellInterface for Service<K, S> {
    shell_commands!();

    fn boost_application_thread_resource_limit(&self) -> Result {
        self.0.boost_application_thread_resource_limit()
    }

    fn get_boot_finished_event_handle(&self) -> Result<OutCopyHandle> {
        Ok(OutCopyHandle::Kept(self.0.boot_finished_event()))
    }
}

impl<K: Kernel + Send, S: Services + Send> IDeprecatedShellInterface for Service<K, S> {
    shell_commands!();

    fn cleanup_process(&self, process_id: u64) -> Result {
        self.0.cleanup_process(process_id)
    }

    fn clear_exception_occurred(&self, process_id: u64) -> Result {
        self.0.clear_exception_occurred(process_id)
    }
}

macro_rules! debug_monitor_commands {
    () => {
        fn get_exception_process_id_list(&self, mut process_ids: OutArray<'_, u64>) -> Result<u32> {
            check_size(process_ids.len())?;
            let count = self
                .0
                .processes_with_exception(process_ids.len(), |index, id| {
                    process_ids.set(index, &id);
                });
            Ok(count as u32)
        }

        fn start_process(&self, process_id: u64) -> Result {
            self.0.start_process(process_id)
        }

        fn get_process_id(&self, program_id: ProgramId) -> Result<u64> {
            self.0.process_id(program_id)
        }

        fn hook_to_create_process(&self, program_id: ProgramId) -> Result<OutCopyHandle> {
            self.0
                .hook_to_create_process(program_id)
                .map(OutCopyHandle::Kept)
        }

        fn get_application_process_id(&self) -> Result<u64> {
            self.0.application_process_id()
        }

        fn hook_to_create_application_process(&self) -> Result<OutCopyHandle> {
            self.0
                .hook_to_create_application_process()
                .map(OutCopyHandle::Kept)
        }

        fn get_program_id(&self, process_id: u64) -> Result<ProgramId> {
            self.0.program_id(process_id)
        }

        fn get_process_info(
            &self,
            process_id: u64,
        ) -> Result<(OutCopyHandle, ProgramLocation, OverrideStatus)> {
            let (handle, location, status) = self.0.process_info(process_id)?;
            Ok((OutCopyHandle::Kept(handle), location, status))
        }

        fn get_current_limit_info(
            &self,
            group: ResourceLimitGroup,
            resource: u32,
        ) -> Result<(i64, i64)> {
            self.0
                .current_limit_info(group, LimitableResource(resource))
        }
    };
}

fn check_size(size: usize) -> Result {
    match i32::try_from(size) {
        Ok(_) => Ok(()),
        Err(_) => Err(pm::INVALID_SIZE),
    }
}

impl<K: Kernel + Send, S: Services + Send> IDebugMonitorInterface for Service<K, S> {
    debug_monitor_commands!();

    fn clear_hook(&self, which: u32) -> Result {
        self.0.clear_hook(which);
        Ok(())
    }
}

impl<K: Kernel + Send, S: Services + Send> IDeprecatedDebugMonitorInterface for Service<K, S> {
    debug_monitor_commands!();

    /// The original never had anything to return here.
    fn get_module_id_list(&self, output: OutBuffer<'_>, _unused: u64) -> Result<u32> {
        check_size(output.len())?;
        Ok(0)
    }
}

impl<K: Kernel + Send, S: Services + Send> IInformationInterface for Service<K, S> {
    fn get_program_id(&self, process_id: u64) -> Result<ProgramId> {
        self.0.program_id(process_id)
    }

    fn get_applet_resource_limit_current_value(&self) -> Result<ResourceLimitValue> {
        Ok(self.0.applet_resource_limit_current_value())
    }

    fn get_applet_resource_limit_peak_value(&self) -> Result<ResourceLimitValue> {
        Ok(self.0.applet_resource_limit_peak_value())
    }

    fn get_process_id(&self, program_id: ProgramId) -> Result<u64> {
        self.0.process_id(program_id)
    }

    fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool> {
        self.0.has_launched_boot_program(program_id)
    }

    fn get_process_info(&self, process_id: u64) -> Result<(ProgramLocation, OverrideStatus)> {
        let (_, location, status) = self.0.process_info(process_id)?;
        Ok((location, status))
    }
}

/// The service `pm:bm`.
#[derive(Debug)]
pub struct BootModeService {
    mode: AtomicU32,
    unknown: AtomicU32,
}

impl BootModeService {
    pub const fn new() -> Self {
        Self {
            mode: AtomicU32::new(BootMode::NORMAL.0),
            unknown: AtomicU32::new(0),
        }
    }
}

impl Default for BootModeService {
    fn default() -> Self {
        Self::new()
    }
}

impl IBootModeInterface for BootModeService {
    fn get_boot_mode(&self) -> Result<BootMode> {
        Ok(BootMode(self.mode.load(Relaxed)))
    }

    fn set_maintenance_boot(&self) {
        self.mode.store(BootMode::MAINTENANCE.0, Relaxed);
    }

    fn get_unknown(&self) -> Result<u32> {
        Ok(self.unknown.load(Relaxed))
    }

    fn set_unknown(&self, value: u32) -> Result {
        if value > 3 {
            return Err(pm::UNKNOWN7);
        }
        self.unknown.store(value, Relaxed);
        Ok(())
    }
}
