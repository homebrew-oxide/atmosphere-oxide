// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Detects that the console lost its power.
//!
//! A file in the save data exists while the console runs. If it is there at the start, there was no
//! proper shutdown. Then a report tells about it, with what the file says about the programs that
//! ran.

use alloc::vec::Vec;

use ams_fs::Path;
use ams_results::{Result, erpt, fs};
use ams_util::KIB;
use bytemuck::{Pod, Zeroable};

use crate::files::{Files, Place};
use crate::format::Output;
use crate::record::{Contexts, copy_data};
use crate::{CategoryId, ContextEntry, ContextRecord, FieldEntry};

const PATH: Path<'static> = Path::from_static("/forced-shutdown");
const BUFFER_SIZE: usize = KIB;
const VERSION: u32 = 1;

/// The categories in the file.
pub(crate) const CATEGORIES: [CategoryId; 3] = [
    CategoryId::RUNNING_APPLICATION_INFO,
    CategoryId::RUNNING_APPLET_INFO,
    CategoryId::FOCUSED_APPLET_HISTORY_INFO,
];

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Header {
    version: u32,
    context_count: u32,
}

/// Comes before the fields and the data of a category.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct EntryHeader {
    version: u32,
    category: CategoryId,
    field_count: u32,
    data_size: u32,
}

struct Context {
    version: u32,
    category: CategoryId,
    /// If there are none, the file does not have the category.
    fields: Vec<FieldEntry>,
    data: Vec<u8>,
}

/// What the next start should know.
pub(crate) struct ForcedShutdownContexts([Context; CATEGORIES.len()]);

impl ForcedShutdownContexts {
    pub fn new() -> Self {
        Self(CATEGORIES.map(|category| Context {
            version: 0,
            category,
            fields: Vec::new(),
            data: Vec::new(),
        }))
    }

    /// Remembers a context if it is in one of the [`CATEGORIES`], and returns whether it is.
    #[doc(alias = "SubmitContextForForcedShutdownDetection")]
    pub fn submit(&mut self, entry: &ContextEntry, data: &[u8]) -> bool {
        let is_same = |context: &&mut Context| context.category == entry.category;
        let Some(context) = self.0.iter_mut().find(is_same) else {
            return false;
        };
        // The server rejects entries with more fields later.
        let fields = entry.fields.get(..entry.field_count as usize);
        let fields = fields.unwrap_or_default();
        context.version = entry.version;
        context.fields.clear();
        context.data.clear();
        // Without memory the file does not have the category.
        if context.data.try_reserve(data.len()).is_ok()
            && context.fields.try_reserve(fields.len()).is_ok()
        {
            context.data.extend_from_slice(data);
            context.fields.extend_from_slice(fields);
        }
        true
    }

    #[doc(alias = "SaveForcedShutdownContext")]
    pub fn save(&self, files: &Files) -> Result {
        let contexts = || self.0.iter().filter(|context| !context.fields.is_empty());
        files.write(Place::SaveData, PATH, BUFFER_SIZE, |writer| {
            writer.write(bytemuck::bytes_of(&Header {
                version: VERSION,
                context_count: contexts().count() as u32,
            }))?;
            for context in contexts() {
                writer.write(bytemuck::bytes_of(&EntryHeader {
                    version: context.version,
                    category: context.category,
                    field_count: context.fields.len() as u32,
                    data_size: context.data.len() as u32,
                }))?;
                writer.write(bytemuck::cast_slice(&context.fields))?;
                writer.write(&context.data)?;
            }
            Ok(())
        })?;
        files.commit()
    }
}

/// Returns whether the file is there.
#[doc(alias = "IsForceShutdownDetected")]
pub(crate) fn is_detected(files: &Files) -> bool {
    files.exists(Place::SaveData, PATH)
}

/// Submits the contexts in the file up to the first damaged one.
#[doc(alias = "LoadForcedShutdownContext")]
pub(crate) fn load(files: &Files, contexts: &mut Contexts) -> Result {
    let mut reader = files.open(Place::SaveData, PATH, BUFFER_SIZE)?;
    let mut read = |bytes: &mut [u8]| reader.read_exact(bytes, erpt::NOT_FOUND);

    let mut header = Header::zeroed();
    read(bytemuck::bytes_of_mut(&mut header))?;
    if header.version != VERSION {
        return Ok(());
    }
    for _ in 0..header.context_count {
        let mut entry_header = EntryHeader::zeroed();
        read(bytemuck::bytes_of_mut(&mut entry_header))?;
        let mut entry = ContextEntry::new(entry_header.category);
        entry.version = entry_header.version;
        entry.field_count = entry_header.field_count;
        let fields = entry.fields.get_mut(..entry.field_count as usize);
        let fields = fields.ok_or(erpt::INVALID_ARGUMENT)?;
        read(bytemuck::cast_slice_mut(fields))?;

        let mut result = Ok(());
        let data = copy_data(entry_header.data_size as usize, |data| result = read(data))?;
        result?;
        contexts.submit(ContextRecord::from_entry(&entry, data)?)?;
    }
    Ok(())
}

/// Deletes the file. It is not an error if there is none.
#[doc(alias = "FinalizeForcedShutdownDetection")]
pub(crate) fn finish(files: &Files) -> Result {
    match invalidate(files) {
        Err(error) if error.code() == fs::PATH_NOT_FOUND => Ok(()),
        result => result,
    }
}

/// Deletes the file.
#[doc(alias = "InvalidateForcedShutdownDetection")]
pub(crate) fn invalidate(files: &Files) -> Result {
    files.delete(Place::SaveData, PATH)?;
    files.commit()
}
