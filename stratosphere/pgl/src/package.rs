// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use alloc::vec::Vec;

use ams_fs::path::ENTRY_NAME_LENGTH_MAX;
use ams_fs::{DirectoryEntry, DirectoryEntryType, FileSystem, OpenDirectoryMode};
use ams_ncm::Path;
use ams_ncm::meta::PackagedContentMetaReader;
use ams_ncm_types::ContentType;
use ams_pgl::ProgramLaunchProperty;
use ams_results::{Result, fs, pgl};

use crate::system::System;

#[doc(alias = "ExtensionType")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    #[doc(alias = "Nsp")]
    File,
    /// A directory with the files of the contents, which only has one program.
    #[doc(alias = "Nspd")]
    Directory,
}

/// A package with a program on a computer.
#[doc(alias = "HostPackageReader")]
pub struct HostPackage {
    path: Path,
    kind: Kind,
    contents: Arc<dyn FileSystem>,
    content_meta: Vec<u8>,
}

fn has_suffix(name: &[u8], suffix: &str) -> bool {
    let start = name.len().checked_sub(suffix.len());
    start.is_some_and(|start| name[start..].eq_ignore_ascii_case(suffix.as_bytes()))
}

impl HostPackage {
    /// Opens a package. `path` ends before the first zero.
    #[doc(alias = "Initialize")]
    pub fn open(system: &impl System, path: &[u8]) -> Result<Self> {
        const PROGRAM: &str = "program0.ncd/";

        let mut path = path.split(|byte| *byte == 0).next().unwrap_or_default();
        if path.len() >= ENTRY_NAME_LENGTH_MAX {
            return Err(pgl::BUFFER_NOT_ENOUGH);
        }
        if has_suffix(path, PROGRAM) {
            path = &path[..path.len() - PROGRAM.len()];
        }
        let kind = if has_suffix(path, ".nsp") {
            Kind::File
        } else if has_suffix(path, ".nspd") || has_suffix(path, ".nspd/") {
            Kind::Directory
        } else {
            return Err(fs::PATH_NOT_FOUND);
        };

        let path = Path::new(path)?;
        let mut package = Self {
            path,
            kind,
            contents: system.open_package(&path)?,
            content_meta: Vec::new(),
        };
        let content_meta = match kind {
            Kind::File => package.find(".cnmt.nca")?,
            Kind::Directory => package.find("meta0.ncd")?,
        };
        let content_meta = content_meta.ok_or(pgl::CONTENT_META_NOT_FOUND)?;
        package.content_meta = system.read_content_meta(&content_meta)?;
        Ok(package)
    }

    /// Describes the program in the package.
    #[doc(alias = "ReadProgramInfo")]
    pub fn program(&self) -> Result<ProgramLaunchProperty> {
        let reader = PackagedContentMetaReader::new(&self.content_meta)?;
        let id_offset = match self.kind {
            Kind::File => {
                let program = reader.content_by_type(ContentType::PROGRAM);
                let program = program.ok_or(pgl::APPLICATION_CONTENT_NOT_FOUND)?;
                program.info.id_offset
            }
            Kind::Directory => 0,
        };
        let key = reader.key();
        let mut property =
            ProgramLaunchProperty::new(key.id, key.version, ContentType::PROGRAM, id_offset);
        property.content_meta_type = key.content_type;
        Ok(property)
    }

    #[doc(alias = "GetContentPath")]
    pub fn program_path(&self, id_offset: u8) -> Result<Path> {
        let path = match self.kind {
            Kind::File => {
                let program = PackagedContentMetaReader::new(&self.content_meta)?
                    .content_by_type_and_id_offset(ContentType::PROGRAM, id_offset)
                    .ok_or(pgl::APPLICATION_CONTENT_NOT_FOUND)?;
                self.find(&alloc::format!("{}.nca", program.info.content_id))?
            }
            Kind::Directory => self.find("program0.ncd")?,
        };
        path.ok_or(pgl::APPLICATION_CONTENT_NOT_FOUND)
    }

    /// Returns the whole path of the first content with an ending.
    #[doc(alias = "SearchContent")]
    fn find(&self, suffix: &str) -> Result<Option<Path>> {
        let mode = match self.kind {
            Kind::File => OpenDirectoryMode::FILE,
            Kind::Directory => OpenDirectoryMode::DIRECTORY,
        };
        let directory = self.contents.open_directory(ams_fs::Path::ROOT, mode)?;
        let mut entry = DirectoryEntry::default();
        while directory.read(core::slice::from_mut(&mut entry))? != 0 {
            if !has_suffix(entry.name(), suffix) {
                continue;
            }
            let mut path = [self.path.as_bytes(), entry.name()].join(&b'/');
            if path.len() + 1 >= ENTRY_NAME_LENGTH_MAX {
                return Err(pgl::BUFFER_NOT_ENOUGH);
            }
            if entry.entry_type() == DirectoryEntryType::DIRECTORY {
                path.push(b'/');
            }
            return Path::new(&path).map(Some);
        }
        Ok(None)
    }
}
