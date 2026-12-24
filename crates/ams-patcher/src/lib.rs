// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Patches in the formats IPS and IPS32 for modules, from the SD card.
//!
//! The patch of a module is `/atmosphere/<kind>/<any name>/<module ID>.ips`.

#![no_std]
#![forbid(unsafe_code)]

use ams_fs::{DirectoryEntry, File, FileSystem, OpenDirectoryMode, OpenMode, PathBuf};
use ams_os::expect_success;
use ams_ro::ModuleId;

const EXTENSION: &[u8] = b".ips";

/// Where a patch goes.
#[derive(Debug)]
pub struct Target<'a> {
    pub module_id: ModuleId,
    pub module: &'a mut [u8],
    /// Where `module` starts in the file that the patches are for.
    pub offset: usize,
    /// Patches do not change what is before this offset of the file. It is not less than `offset`.
    pub protected_size: usize,
}

/// Applies all patches for a module that are in a directory in `/atmosphere`.
///
/// # Panics
///
/// Panics if a patch ends too early or starts after the end of the module.
#[doc(alias = "LocateAndApplyIpsPatchesToModule")]
pub fn apply_patches(file_system: &dyn FileSystem, directory: &str, target: &mut Target<'_>) {
    assert!(target.offset <= target.protected_size);
    let Ok(mut path) = PathBuf::fixed(format_args!("/atmosphere/{directory}")) else {
        return;
    };
    let directories = OpenDirectoryMode::DIRECTORY;
    for_each_entry(file_system, &mut path, directories, &mut |path| {
        for_each_entry(file_system, path, OpenDirectoryMode::FILE, &mut |path| {
            if is_patch_for(path.as_path().as_bytes(), &target.module_id)
                && let Ok(file) = file_system.open_file(path.as_path(), OpenMode::READ)
            {
                apply_file(&*file, target);
            }
        });
    });
}

/// Calls a function with the path of each entry. Errors end the directory early.
fn for_each_entry(
    file_system: &dyn FileSystem,
    path: &mut PathBuf,
    mode: OpenDirectoryMode,
    f: &mut dyn FnMut(&mut PathBuf),
) {
    let Ok(directory) = file_system.open_directory(path.as_path(), mode) else {
        return;
    };
    let mut entry = [DirectoryEntry::default()];
    while directory.read(&mut entry) == Ok(1) {
        if path.append_child(entry[0].name()).is_ok() {
            f(path);
            expect_success(path.remove_child());
        }
    }
}

/// Returns whether the file has the ID of the module as its name, maybe without zeros at the end.
#[doc(alias = "IsIpsFileForModule")]
fn is_patch_for(path: &[u8], module_id: &ModuleId) -> bool {
    let name = path.rsplit(|&byte| byte == b'/').next().unwrap_or_default();
    let Some((digits, [])) = name
        .strip_suffix(EXTENSION)
        .map(<[u8]>::as_chunks::<2>)
        .filter(|(digits, _)| (1..=ModuleId::SIZE).contains(&digits.len()))
    else {
        return false;
    };
    let nibble = |digit| char::from(digit).to_digit(16);
    let (named, rest) = module_id.0.split_at(digits.len());
    let is_same = |(&[high, low], &byte): (&[u8; 2], &u8)| {
        nibble(high) == Some(u32::from(byte >> 4)) && nibble(low) == Some(u32::from(byte & 0xF))
    };
    digits.iter().zip(named).all(is_same) && rest.iter().all(|&byte| byte == 0)
}

/// Reads a file from the start to the end.
struct Reader<'a> {
    file: &'a dyn File,
    offset: i64,
}

impl Reader<'_> {
    fn read(&mut self, buffer: &mut [u8]) {
        expect_success(self.file.read_exact(self.offset, buffer));
        self.skip(buffer.len());
    }

    fn skip(&mut self, size: usize) {
        self.offset += size as i64;
    }

    /// Reads a big endian number.
    fn number<const SIZE: usize>(&mut self) -> usize {
        let mut bytes = [0; SIZE];
        self.read(&mut bytes);
        number(&bytes)
    }
}

fn number(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .fold(0, |number, &byte| number << 8 | usize::from(byte))
}

fn apply_file(file: &dyn File, target: &mut Target<'_>) {
    let mut magic = [0; 5];
    if file.read_exact(0, &mut magic).is_err() {
        return;
    }
    let reader = Reader {
        file,
        offset: magic.len() as i64,
    };
    match &magic {
        b"PATCH" => apply(reader, b"EOF", target),
        b"IPS32" => apply(reader, b"EEOF", target),
        _ => {}
    }
}

/// Applies the changes until the offset of one is `end`.
#[doc(alias = "ApplyIpsPatch")]
fn apply<const OFFSET_SIZE: usize>(
    mut reader: Reader<'_>,
    end: &[u8; OFFSET_SIZE],
    target: &mut Target<'_>,
) {
    loop {
        let mut offset = [0; OFFSET_SIZE];
        reader.read(&mut offset);
        if offset == *end {
            break;
        }
        let offset = number(&offset);
        match reader.number::<2>() {
            0 => {
                let size = reader.number::<2>();
                let value = reader.number::<1>() as u8;
                if let Some((_, bytes)) = destination(target, offset, size) {
                    bytes.fill(value);
                }
            }
            size => {
                let start = reader.offset;
                if let Some((skipped, bytes)) = destination(target, offset, size) {
                    reader.skip(skipped);
                    // The service does not get the memory of the module itself, which belongs to
                    // another process.
                    let mut buffer = [0; 0x200];
                    for bytes in bytes.chunks_mut(buffer.len()) {
                        let buffer = &mut buffer[..bytes.len()];
                        reader.read(buffer);
                        bytes.copy_from_slice(buffer);
                    }
                }
                reader.offset = start + size as i64;
            }
        }
    }
}

/// Returns the bytes that a change may write to, and how many bytes before them it must not.
fn destination<'a>(
    target: &'a mut Target<'_>,
    offset: usize,
    size: usize,
) -> Option<(usize, &'a mut [u8])> {
    let end = offset + size;
    if offset < target.protected_size && end <= target.protected_size {
        return None;
    }
    let start = offset.max(target.protected_size);
    let end = (end - target.offset).min(target.module.len());
    let bytes = target.module.get_mut(start - target.offset..end);
    Some((
        start - offset,
        bytes.expect("the patch starts after the end of the module"),
    ))
}

#[cfg(test)]
mod tests;
