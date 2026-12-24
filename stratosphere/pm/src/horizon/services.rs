// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The services that the process manager uses. All of them come from programs of the kernel, except
//! `mitm:pm`, which appears later.

use ams_boot2::PreSdCardSystem;
use ams_fs_client::{ServiceObject, open_program_registry};
use ams_fssrv_sf::ProgramRegistryClient;
use ams_ldr::{CreateProcessFlags, PinId, ProgramAttributes, ProgramInfo};
use ams_mitm::pm::PmInterfaceClient;
use ams_ncm_types::{ProgramId, ProgramLocation};
use ams_os::{Mutex, expect_success, target_firmware};
use ams_pm_server::{Registry, Services};
use ams_results::Result;
use ams_sf::{Session, TargetFirmware};
use ams_sm::{Manager, OverrideStatus, ServiceManager, ServiceName};
use ams_spl::{General, MemoryArrangement, SocType, Spl};
use ams_svc_user::{Handle, OwnedHandle};

pub struct Registries {
    programs: ProgramRegistryClient<ServiceObject>,
    pub manager: Manager,
}

impl Registries {
    pub fn open(services: &ServiceManager) -> Self {
        Self {
            programs: expect_success(open_program_registry()),
            manager: expect_success(Manager::open(services)),
        }
    }
}

impl Registry for Registries {
    fn register_program(
        &self,
        process_id: u64,
        location: ProgramLocation,
        access_control_info: &[u8],
        access_control_descriptor: &[u8],
    ) -> Result {
        self.programs.register_program(
            process_id,
            location.program_id,
            location.storage_id,
            access_control_info,
            access_control_info.len() as i64,
            access_control_descriptor,
            access_control_descriptor.len() as i64,
        )
    }

    fn unregister_program(&self, process_id: u64) -> Result {
        self.programs.unregister_program(process_id)
    }

    fn register_process(
        &self,
        process_id: u64,
        program_id: ProgramId,
        status: OverrideStatus,
        acid_sac: &[u8],
        aci_sac: &[u8],
    ) -> Result {
        self.manager
            .register_process(process_id, program_id.0, status, acid_sac, aci_sac)
    }

    fn unregister_process(&self, process_id: u64) -> Result {
        self.manager.unregister_process(process_id)
    }
}

pub struct System {
    services: ServiceManager,
    registries: Registries,
    loader: ams_ldr::ProcessManager,
    secure_monitor: Spl<General>,
    /// The program behind it only starts to run after this one.
    mitm: Mutex<Option<PmInterfaceClient<Session>>>,
}

impl System {
    pub fn open(services: ServiceManager, registries: Registries) -> Self {
        Self {
            loader: expect_success(ams_ldr::ProcessManager::open(&services)),
            secure_monitor: expect_success(Spl::open(&services)),
            mitm: Mutex::new(None),
            services,
            registries,
        }
    }
}

impl Registry for System {
    fn register_program(
        &self,
        process_id: u64,
        location: ProgramLocation,
        access_control_info: &[u8],
        access_control_descriptor: &[u8],
    ) -> Result {
        self.registries.register_program(
            process_id,
            location,
            access_control_info,
            access_control_descriptor,
        )
    }

    fn unregister_program(&self, process_id: u64) -> Result {
        self.registries.unregister_program(process_id)
    }

    fn register_process(
        &self,
        process_id: u64,
        program_id: ProgramId,
        status: OverrideStatus,
        acid_sac: &[u8],
        aci_sac: &[u8],
    ) -> Result {
        self.registries
            .register_process(process_id, program_id, status, acid_sac, aci_sac)
    }

    fn unregister_process(&self, process_id: u64) -> Result {
        self.registries.unregister_process(process_id)
    }
}

impl PreSdCardSystem for System {
    fn wait_service(&self, name: ServiceName) -> Result {
        self.services.wait_service(name)
    }

    fn wait_mitm(&self, name: ServiceName) -> Result {
        self.services.wait_mitm(name)
    }

    fn wait_settings(&self) -> Result {
        self.services.wait_settings()
    }

    fn soc_type(&self) -> Result<SocType> {
        Ok(self.secure_monitor.soc_type())
    }
}

impl Services for System {
    fn program_info(
        &self,
        location: ProgramLocation,
        attributes: ProgramAttributes,
    ) -> Result<ProgramInfo> {
        self.loader.program_info(location, attributes)
    }

    fn program_info_with_override(
        &self,
        location: ProgramLocation,
        attributes: ProgramAttributes,
    ) -> Result<(ProgramInfo, OverrideStatus)> {
        self.loader.program_info_with_override(location, attributes)
    }

    fn pin_program(&self, location: ProgramLocation, status: OverrideStatus) -> Result<PinId> {
        self.loader.pin_program_with_override(location, status)
    }

    fn unpin_program(&self, id: PinId) -> Result {
        self.loader.unpin_program(id)
    }

    fn create_process(
        &self,
        id: PinId,
        flags: CreateProcessFlags,
        resource_limit: Handle,
        attributes: ProgramAttributes,
    ) -> Result<OwnedHandle> {
        self.loader
            .create_process(id, flags, resource_limit, attributes)
    }

    fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool> {
        self.loader.has_launched_boot_program(program_id)
    }

    fn disable_program_verification(&self) -> Result {
        match target_firmware() >= TargetFirmware::V10_0_0 {
            true => self.loader.set_enabled_program_verification(false),
            false => (self.registries.programs).set_enabled_program_verification(false),
        }
    }

    fn prepare_launch_program(
        &self,
        program_id: ProgramId,
        status: OverrideStatus,
        is_application: bool,
    ) -> Result<u64> {
        let mut mitm = self.mitm.lock();
        let mitm = mitm.get_or_insert_with(|| {
            let session = self.services.get_service(ams_mitm::pm::SERVICE_NAME);
            expect_success(session.and_then(Session::new)).into()
        });
        mitm.prepare_launch_program(program_id.0, status, is_application)
    }

    fn memory_arrangement(&self) -> MemoryArrangement {
        self.secure_monitor.memory_arrangement()
    }

    fn is_program_verification_disabled(&self) -> bool {
        self.secure_monitor.is_program_verification_disabled()
    }

    fn is_recovery_boot(&self) -> bool {
        self.secure_monitor.is_recovery_boot()
    }
}
