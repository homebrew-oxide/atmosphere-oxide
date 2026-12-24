// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console with files, whose kernel only creates processes.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use ams_fs::{CodeVerificationData, ContentAttributes, FileSystem};
use ams_fs_atmosphere::ProgramCode;
use ams_fs_mock::MockFileSystem;
use ams_fssystem_fs::external_code;
use ams_ncm::Path;
use ams_ncm_types::{ProgramId, ProgramLocation, StorageId};
use ams_os::{MEMORY_PAGE_SIZE, Mutex};
use ams_results::{Error, Result, fs, lr};
use ams_ro::ModuleId;
use ams_sm::OverrideStatus;
use ams_svc::{CreateProcessParameter, MemoryPermission};
use ams_svc_user::simulation::{OtherProcess, add_process, process_handle};
use ams_svc_user::{Handle, OwnedHandle, process_id};

use crate::System;

const PAGE: usize = MEMORY_PAGE_SIZE;

/// What the loader did for a process.
#[derive(Clone)]
pub struct Process {
    pub parameter: CreateProcessParameter,
    pub capabilities: Vec<u32>,
    /// The memory from the address of the code on.
    pub memory: Vec<u8>,
    /// The permission of each page.
    pub permissions: Vec<MemoryPermission>,
    mappings: usize,
}

impl Process {
    fn range(&self, address: u64, size: usize) -> std::ops::Range<usize> {
        let start = (address - self.parameter.code_address) as usize;
        assert!(size > 0 && start.is_multiple_of(PAGE) && size.is_multiple_of(PAGE));
        assert!(start + size <= self.memory.len());
        start..start + size
    }

    pub fn read(&self, address: u64, size: usize) -> &[u8] {
        &self.memory[self.range(address, size)]
    }

    pub fn permissions(&self, address: u64, size: usize) -> &[MemoryPermission] {
        let range = self.range(address, size);
        &self.permissions[range.start / PAGE..range.end / PAGE]
    }
}

type Processes = Arc<Mutex<BTreeMap<u64, Process>>>;

/// A copy of the memory of a process that goes back when it is dropped.
pub struct Copied {
    processes: Processes,
    id: u64,
    address: u64,
    data: Vec<u8>,
}

impl Deref for Copied {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.data
    }
}

impl DerefMut for Copied {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }
}

impl Drop for Copied {
    fn drop(&mut self) {
        let mut processes = self.processes.lock();
        let process = processes.get_mut(&self.id).unwrap();
        let range = process.range(self.address, self.data.len());
        process.memory[range].copy_from_slice(&self.data);
        process.mappings -= 1;
    }
}

/// The installed files of a program.
#[derive(Clone, Default)]
pub struct Content {
    pub files: MockFileSystem,
    pub verification_data: CodeVerificationData,
}

/// What the location resolvers return, and what the loader told them.
#[derive(Default)]
pub struct Paths {
    pub registered: BTreeMap<ProgramId, Path>,
    pub programs: BTreeMap<(StorageId, ProgramId), Path>,
    pub html_documents: BTreeMap<(StorageId, ProgramId), Path>,
}

#[derive(Default)]
pub struct Settings {
    pub is_development: bool,
    pub is_usb_30_force_enabled: bool,
    /// What the random numbers are, unless they are too large.
    pub random: u64,
    /// Packages that take the place of installed files.
    pub packages: BTreeMap<ProgramId, MockFileSystem>,
    /// The files that a program has if the user replaces single ones.
    pub redirected: BTreeMap<ProgramId, MockFileSystem>,
    pub hbl: Option<MockFileSystem>,
    pub overrides: BTreeMap<ProgramId, OverrideStatus>,
    pub patches: Vec<(ModuleId, usize, u8)>,
    /// What the next change of a permission returns.
    pub permission_error: Option<Error>,
}

pub struct Console {
    pub processes: Processes,
    pub contents: Mutex<BTreeMap<ProgramId, Content>>,
    pub paths: Mutex<Paths>,
    pub settings: Mutex<Settings>,
}

const FIRST_PROCESS: u64 = 0x80;

impl Console {
    pub fn new() -> Self {
        Self {
            processes: Processes::default(),
            contents: Mutex::new(BTreeMap::new()),
            paths: Mutex::new(Paths::default()),
            settings: Mutex::new(Settings::default()),
        }
    }

    /// Installs a program.
    pub fn install(&self, location: ProgramLocation, content: &Content) {
        let ProgramLocation {
            program_id,
            storage_id,
            ..
        } = location;
        self.contents.lock().insert(program_id, content.clone());
        let path = Path::format(format_args!("@SystemContent:\\{program_id}")).unwrap();
        let programs = &mut self.paths.lock().programs;
        programs.insert((storage_id, program_id), path);
    }

    pub fn process(&self, id: u64) -> Process {
        let process = self.processes.lock()[&id].clone();
        assert_eq!(process.mappings, 0);
        process
    }
}

#[allow(unsafe_code)]
impl System for Console {
    type Memory = Copied;

    fn create_process(
        &self,
        parameter: &CreateProcessParameter,
        capabilities: &[u32],
    ) -> Result<OwnedHandle> {
        let mut processes = self.processes.lock();
        let id = FIRST_PROCESS + processes.len() as u64;
        let pages = parameter.code_num_pages as usize;
        let process = Process {
            parameter: *parameter,
            capabilities: capabilities.to_vec(),
            memory: vec![0xCC; pages * PAGE],
            permissions: vec![MemoryPermission::NONE; pages],
            mappings: 0,
        };
        processes.insert(id, process);
        add_process(OtherProcess::new(id, parameter.program_id, "new"));
        Ok(process_handle(id))
    }

    unsafe fn map(&self, process: Handle, address: u64, size: usize) -> Result<Copied> {
        let id = process_id(process)?;
        let mut processes = self.processes.lock();
        let process = processes.get_mut(&id).unwrap();
        process.mappings += 1;
        assert_eq!(process.mappings, 1);
        for permission in process.permissions(address, size) {
            assert_eq!(*permission, MemoryPermission::NONE, "the memory is in use");
        }
        Ok(Copied {
            processes: self.processes.clone(),
            id,
            address,
            data: process.read(address, size).to_vec(),
        })
    }

    fn set_permission(
        &self,
        process: Handle,
        address: u64,
        size: u64,
        permission: MemoryPermission,
    ) -> Result {
        if let Some(error) = self.settings.lock().permission_error.take() {
            return Err(error);
        }
        let mut processes = self.processes.lock();
        let process = processes.get_mut(&process_id(process)?).unwrap();
        assert_eq!(process.mappings, 0, "the loader still uses the memory");
        let range = process.range(address, size as usize);
        process.permissions[range.start / PAGE..range.end / PAGE].fill(permission);
        Ok(())
    }

    fn random(&self, max: u64) -> u64 {
        self.settings.lock().random.min(max)
    }

    fn is_development(&self) -> bool {
        self.settings.lock().is_development
    }

    fn is_usb_30_force_enabled(&self) -> bool {
        self.settings.lock().is_usb_30_force_enabled
    }

    fn apply_patches(&self, module_id: ModuleId, module: &mut [u8]) {
        for &(id, offset, value) in &self.settings.lock().patches {
            if id == module_id {
                module[offset] = value;
            }
        }
    }

    fn capture_override_status(&self, program_id: ProgramId) -> OverrideStatus {
        let settings = self.settings.lock();
        let status = settings.overrides.get(&program_id);
        status.copied().unwrap_or_default()
    }

    fn hbl_path(&self) -> Cow<'static, [u8]> {
        Cow::Borrowed(b"/hbl.nsp")
    }

    fn is_sd_card_initialized(&self) -> bool {
        true
    }

    fn open_redirected_code(
        &self,
        program: &ProgramCode<'_>,
        hbl_path: Option<&[u8]>,
        is_specific: bool,
    ) -> Result<Box<dyn FileSystem>> {
        if let Some(external) = external_code::file_system(program.program_id)? {
            return Ok(Box::new(external));
        }
        let settings = self.settings.lock();
        let files = match hbl_path {
            Some(path) => {
                assert_eq!(path, b"/hbl.nsp");
                Some(settings.hbl.as_ref().ok_or(fs::PATH_NOT_FOUND)?)
            }
            None if is_specific => settings.redirected.get(&program.program_id),
            None => None,
        };
        if let Some(files) = files {
            return Ok(Box::new(files.clone()));
        }
        drop(settings);
        self.open_code(program)
    }

    fn open_code(&self, program: &ProgramCode<'_>) -> Result<Box<dyn FileSystem>> {
        if let Some(package) = self.settings.lock().packages.get(&program.program_id) {
            return Ok(Box::new(package.clone()));
        }
        Ok(self.open_installed_code(program)?.0)
    }

    fn open_installed_code(
        &self,
        program: &ProgramCode<'_>,
    ) -> Result<(Box<dyn FileSystem>, CodeVerificationData)> {
        assert!(program.is_sd_card_initialized);
        assert_eq!(program.attributes, ContentAttributes::empty());
        let contents = self.contents.lock();
        let content = contents.get(&program.program_id);
        let content = content.ok_or(fs::PATH_NOT_FOUND)?;
        let expected = format!("@SystemContent:/{}", program.program_id);
        assert_eq!(program.path, expected.as_bytes());
        Ok((Box::new(content.files.clone()), content.verification_data))
    }

    fn registered_program_path(&self, program_id: ProgramId) -> Result<Path> {
        let paths = self.paths.lock();
        let path = paths.registered.get(&program_id);
        path.copied().ok_or(lr::PROGRAM_NOT_FOUND)
    }

    fn program_path(&self, storage_id: StorageId, program_id: ProgramId) -> Result<Path> {
        let paths = self.paths.lock();
        let path = paths.programs.get(&(storage_id, program_id));
        path.copied().ok_or(lr::PROGRAM_NOT_FOUND)
    }

    fn redirect_program_path(
        &self,
        storage_id: StorageId,
        program_id: ProgramId,
        path: &Path,
    ) -> Result {
        let programs = &mut self.paths.lock().programs;
        programs.insert((storage_id, program_id), *path);
        Ok(())
    }

    fn html_document_path(&self, storage_id: StorageId, program_id: ProgramId) -> Result<Path> {
        let paths = self.paths.lock();
        let path = paths.html_documents.get(&(storage_id, program_id));
        path.copied().ok_or(lr::HTML_DOCUMENT_NOT_FOUND)
    }

    fn redirect_html_document_path(
        &self,
        storage_id: StorageId,
        program_id: ProgramId,
        path: &Path,
    ) -> Result {
        let documents = &mut self.paths.lock().html_documents;
        documents.insert((storage_id, program_id), *path);
        Ok(())
    }
}
