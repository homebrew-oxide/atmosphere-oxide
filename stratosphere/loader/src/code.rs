// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Where the files of a program come from.

use alloc::boxed::Box;
use core::fmt;

use ams_fs::{CodeVerificationData, File, FileSystem, OpenMode, PathBuf};
use ams_fs_atmosphere::ProgramCode;
use ams_ldr::ProgramAttributes;
use ams_ncm_types::{ProgramLocation, StorageId};
use ams_results::{Result, fs, lr};
use ams_sm::OverrideStatus;

use crate::System;

/// Returns the path of the content with a program. Programs without a storage only exist on the SD
/// card.
#[doc(alias = "GetProgramPath")]
fn program_path(system: &impl System, location: &ProgramLocation) -> Result<ams_ncm::Path> {
    let ProgramLocation {
        program_id,
        storage_id,
        ..
    } = *location;
    if storage_id == StorageId::NONE {
        return Ok(ams_ncm::Path::from_static("/"));
    }
    assert!(
        storage_id != StorageId::HOST || system.is_development(),
        "only consoles for developers have programs on a computer"
    );
    let mut path = match system.registered_program_path(program_id) {
        Err(lr::PROGRAM_NOT_FOUND) => system.program_path(storage_id, program_id),
        result => result,
    }?;
    let bytes = bytemuck::bytes_of_mut(&mut path);
    for byte in bytes.iter_mut().filter(|byte| **byte == b'\\') {
        *byte = b'/';
    }
    assert!(path.is_valid());
    Ok(path)
}

/// The files of one program.
pub struct Code {
    pub path: ams_ncm::Path,
    /// With everything that the user replaced.
    files: Box<dyn FileSystem>,
    /// The program in whose place the homebrew loader runs.
    replaced_program: Option<Box<dyn FileSystem>>,
    installed: Option<Box<dyn FileSystem>>,
    /// Belongs to the installed files.
    pub verification_data: CodeVerificationData,
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Code")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

fn open(file_system: Option<&dyn FileSystem>, name: &str) -> Result<Box<dyn File>> {
    let path = PathBuf::fixed(format_args!("/{name}"))?;
    let file_system = file_system.ok_or(fs::NOT_MOUNTED)?;
    file_system.open_file(path.as_path(), OpenMode::READ)
}

impl Code {
    #[doc(alias = "ScopedCodeMount")]
    pub fn open(
        system: &impl System,
        location: &ProgramLocation,
        attributes: &ProgramAttributes,
        status: OverrideStatus,
    ) -> Result<Self> {
        let path = program_path(system, location)?;
        let program = ProgramCode {
            path: path.as_bytes(),
            attributes: attributes.content_attributes,
            program_id: location.program_id,
            storage_id: location.storage_id,
            is_sd_card_initialized: system.is_sd_card_initialized(),
        };
        let hbl_path = status.is_hbl().then(|| system.hbl_path());
        let is_specific = status.is_program_specific();
        let files = system.open_redirected_code(&program, hbl_path.as_deref(), is_specific)?;
        let replaced_program = match status.is_hbl() {
            true => Some(system.open_code(&program)?),
            false => None,
        };
        let (installed, verification_data) = match system.open_installed_code(&program) {
            Ok((installed, data)) => (Some(installed), data),
            Err(_) => (None, CodeVerificationData::default()),
        };
        Ok(Self {
            path,
            files,
            replaced_program,
            installed,
            verification_data,
        })
    }

    /// Opens a file with everything that the user replaced.
    pub fn open_file(&self, name: &str) -> Result<Box<dyn File>> {
        open(Some(&*self.files), name)
    }

    /// Opens a file of the program in whose place the homebrew loader runs.
    pub fn open_replaced_file(&self, name: &str) -> Result<Box<dyn File>> {
        open(self.replaced_program.as_deref(), name)
    }

    /// Opens a file as its owner made it.
    pub fn open_original_file(&self, name: &str) -> Result<Box<dyn File>> {
        open(self.installed.as_deref(), name)
    }
}
