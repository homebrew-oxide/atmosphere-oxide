// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::RangeInclusive;
use core::sync::atomic::{AtomicU64, Ordering};

use ams_fs::{try_arc, try_buffer};
use ams_fssrv_sf::IProgramRegistry;
use ams_ncm_types::{ProgramId, StorageId};
use ams_os::Mutex;
use ams_results::{Error, Result, fs};
use ams_sf::{ClientProcessId, InBuffer};

use crate::access_control::AccessControl;

/// The programs that the kernel starts can do everything.
#[doc(alias = "FileAccessControlForInitialProgram")]
const INITIAL_PROGRAM_DATA: [u32; 7] = [1, 0, 0x8000_0000, 0x1C, 0, 0x1C, 0];
#[doc(alias = "FileAccessControlDescForInitialProgram")]
const INITIAL_PROGRAM_DESCRIPTOR: [u32; 11] = [
    1,
    0,
    0x8000_0000,
    0,
    0,
    u32::MAX,
    u32::MAX,
    0,
    0,
    u32::MAX,
    u32::MAX,
];

#[doc(alias = "InvalidProcessId")]
const INVALID_PROCESS_ID: u64 = u64::MAX;

const OUT_OF_MEMORY: Error = fs::ALLOCATION_MEMORY_FAILED_IN_PROGRAM_REGISTRY_MANAGER_A;

/// What the service for files knows about a process.
#[derive(Clone, Debug)]
pub struct ProgramInfo {
    pub process_id: u64,
    pub program_id: ProgramId,
    pub storage_id: StorageId,
    pub access_control: AccessControl,
}

impl ProgramInfo {
    #[doc(alias = "GetProgramInfoForInitialProcess")]
    fn of_initial_process() -> Result<Self> {
        Ok(Self {
            process_id: INVALID_PROCESS_ID,
            program_id: ProgramId::INVALID,
            storage_id: StorageId::NONE,
            access_control: AccessControl::new(
                bytemuck::bytes_of(&INITIAL_PROGRAM_DATA),
                bytemuck::bytes_of(&INITIAL_PROGRAM_DESCRIPTOR),
            )?,
        })
    }
}

/// The processes that run and what they may do.
#[doc(alias("ProgramRegistryManager", "ProgramRegistryServiceImpl"))]
#[derive(Debug)]
pub struct ProgramRegistry {
    initial_process_ids: RangeInclusive<u64>,
    programs: Mutex<Vec<Arc<ProgramInfo>>>,
}

impl ProgramRegistry {
    /// `initial_process_ids` are the processes that the kernel starts. The kernel tells which ones
    /// they are
    /// ([`INITIAL_PROCESS_ID_RANGE`](ams_svc_user::SystemInfoType::INITIAL_PROCESS_ID_RANGE)).
    pub const fn new(initial_process_ids: RangeInclusive<u64>) -> Self {
        Self {
            initial_process_ids,
            programs: Mutex::new(Vec::new()),
        }
    }

    #[doc(alias = "IsInitialProgram")]
    pub fn is_initial_process(&self, process_id: u64) -> bool {
        self.initial_process_ids.contains(&process_id)
    }

    /// Fails with [`fs::INVALID_ARGUMENT`] if the process is registered already.
    #[doc(alias("RegisterProgram", "RegisterProgramInfo"))]
    pub fn register(&self, info: ProgramInfo) -> Result {
        let info = try_arc(info, OUT_OF_MEMORY)?;
        let mut programs = self.programs.lock();
        if (programs.iter()).any(|other| other.process_id == info.process_id) {
            return Err(fs::INVALID_ARGUMENT.into());
        }
        programs.try_reserve(1).map_err(|_| OUT_OF_MEMORY)?;
        programs.push(info);
        Ok(())
    }

    /// Fails with [`fs::INVALID_ARGUMENT`] if the process is not registered.
    #[doc(alias("UnregisterProgram", "UnregisterProgramInfo"))]
    pub fn unregister(&self, process_id: u64) -> Result {
        let mut programs = self.programs.lock();
        let index = programs
            .iter()
            .position(|info| info.process_id == process_id)
            .ok_or(fs::INVALID_ARGUMENT)?;
        programs.remove(index);
        Ok(())
    }

    /// Processes that the kernel started need no registration.
    #[doc(alias = "GetProgramInfo")]
    pub fn by_process_id(&self, process_id: u64) -> Result<Arc<ProgramInfo>> {
        if self.is_initial_process(process_id) {
            return try_arc(ProgramInfo::of_initial_process()?, OUT_OF_MEMORY);
        }
        self.find(|info| info.process_id == process_id)
    }

    #[doc(alias = "GetProgramInfoByProgramId")]
    pub fn by_program_id(&self, program_id: ProgramId) -> Result<Arc<ProgramInfo>> {
        self.find(|info| info.program_id == program_id)
    }

    fn find(&self, matches: impl Fn(&ProgramInfo) -> bool) -> Result<Arc<ProgramInfo>> {
        let programs = self.programs.lock();
        let info = programs.iter().find(|info| matches(info));
        info.cloned().ok_or(fs::PROGRAM_INFO_NOT_FOUND)
    }
}

/// Lets the process manager tell which programs run. Only processes that the kernel started can.
#[doc(alias = "ProgramRegistryImpl")]
#[derive(Debug)]
pub struct ProgramRegistryService {
    registry: &'static ProgramRegistry,
    process_id: AtomicU64,
}

impl ProgramRegistryService {
    pub const fn new(registry: &'static ProgramRegistry) -> Self {
        Self {
            registry,
            process_id: AtomicU64::new(INVALID_PROCESS_ID),
        }
    }

    fn check_client(&self) -> Result {
        let process_id = self.process_id.load(Ordering::Relaxed);
        match self.registry.is_initial_process(process_id) {
            true => Ok(()),
            false => Err(fs::PERMISSION_DENIED.into()),
        }
    }
}

impl IProgramRegistry for ProgramRegistryService {
    fn register_program(
        &self,
        process_id: u64,
        program_id: ProgramId,
        storage_id: StorageId,
        data: InBuffer<'_>,
        data_size: i64,
        descriptor: InBuffer<'_>,
        descriptor_size: i64,
    ) -> Result {
        self.check_client()?;
        let data_size = checked_size(&data, data_size)?;
        let descriptor_size = checked_size(&descriptor, descriptor_size)?;
        self.registry.register(ProgramInfo {
            process_id,
            program_id,
            storage_id,
            access_control: AccessControl::new(
                &read(&data, data_size)?,
                &read(&descriptor, descriptor_size)?,
            )?,
        })
    }

    fn unregister_program(&self, process_id: u64) -> Result {
        self.check_client()?;
        self.registry.unregister(process_id)
    }

    fn set_current_process(&self, client: ClientProcessId) -> Result {
        self.process_id.store(client.0, Ordering::Relaxed);
        Ok(())
    }

    /// Fails with [`fs::NOT_IMPLEMENTED`], where upstream ends the program.
    fn set_enabled_program_verification(&self, _is_enabled: bool) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }
}

fn checked_size(buffer: &InBuffer<'_>, size: i64) -> Result<usize> {
    usize::try_from(size)
        .ok()
        .filter(|&size| size <= buffer.len())
        .ok_or(fs::INVALID_SIZE)
}

fn read(buffer: &InBuffer<'_>, size: usize) -> Result<Vec<u8>> {
    let mut bytes = try_buffer(size, OUT_OF_MEMORY)?;
    buffer.copy_to(&mut bytes);
    Ok(bytes)
}

/// What further clients get after the first one.
#[doc(alias = "InvalidProgramRegistryImpl")]
#[derive(Debug)]
pub struct InvalidProgramRegistryService;

impl IProgramRegistry for InvalidProgramRegistryService {
    fn register_program(
        &self,
        _process_id: u64,
        _program_id: ProgramId,
        _storage_id: StorageId,
        _data: InBuffer<'_>,
        _data_size: i64,
        _descriptor: InBuffer<'_>,
        _descriptor_size: i64,
    ) -> Result {
        Err(fs::PORT_ACCEPTABLE_COUNT_LIMITED)
    }

    fn unregister_program(&self, _process_id: u64) -> Result {
        Err(fs::PORT_ACCEPTABLE_COUNT_LIMITED)
    }

    fn set_current_process(&self, _client: ClientProcessId) -> Result {
        Err(fs::PORT_ACCEPTABLE_COUNT_LIMITED)
    }

    fn set_enabled_program_verification(&self, _is_enabled: bool) -> Result {
        Err(fs::PORT_ACCEPTABLE_COUNT_LIMITED)
    }
}
