// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! PFS0, the archive of an NSP and of the code of a system module.

use std::path::Path;

use crate::fields::{put_u32, put_u64, u32_of};
use crate::{Error, Result, read};

const HEADER: usize = 0x10;
const ENTRY: usize = 0x18;

/// Packs files in the given order, like `build_pfs0`.
pub fn build(files: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    let strings: usize = files.iter().map(|(name, _)| name.len() + 1).sum();
    let strings = strings.next_multiple_of(0x20);
    let mut out = vec![0; HEADER + files.len() * ENTRY + strings];
    out[..4].copy_from_slice(b"PFS0");
    put_u32(&mut out, 4, u32_of(files.len())?);
    put_u32(&mut out, 8, u32_of(strings)?);
    let mut name_offset = 0;
    let mut data_offset = 0;
    for (index, (name, data)) in files.iter().enumerate() {
        let entry = HEADER + index * ENTRY;
        put_u64(&mut out, entry, data_offset);
        put_u64(&mut out, entry + 8, data.len() as u64);
        put_u32(&mut out, entry + 0x10, u32_of(name_offset)?);
        let start = HEADER + files.len() * ENTRY + name_offset;
        out[start..start + name.len()].copy_from_slice(name.as_bytes());
        name_offset += name.len() + 1;
        data_offset += data.len() as u64;
    }
    for (_, data) in files {
        out.extend_from_slice(data);
    }
    Ok(out)
}

/// Packs the files of a folder, sorted by name. Folders in it are left out.
pub fn from_directory(directory: &Path) -> Result<Vec<u8>> {
    let error = |error| Error::new(format!("{}: {error}", directory.display()));
    let mut files = Vec::new();
    for entry in std::fs::read_dir(directory).map_err(error)? {
        let path = entry.map_err(error)?.path();
        if path.is_dir() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| Error::new(format!("{}: not a UTF-8 name", path.display())))?;
        files.push((name.to_owned(), read(&path)?));
    }
    files.sort();
    let files: Vec<_> = files
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    build(&files)
}
