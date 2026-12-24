// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The cheats for the current application and the files they come from.
//!
//! A cheat file has names in brackets, each before the opcodes of its cheat. The name of the master
//! cheat, which always runs, is in braces:
//!
//! ```text
//! {Setup}
//! 580F0000 01234567
//!
//! [Infinite lives]
//! 04000000 0012AB34 00000063
//! ```
//!
//! The file `toggles.txt` tells which cheats of all versions of a program run:
//!
//! ```text
//! [Infinite lives]
//! true
//! ```

use alloc::format;
use alloc::string::String;

use ams_dmnt::{CheatDefinition, CheatEntry};
use ams_fs::{CreateOption, File, OpenMode, WriteOption};
use ams_fs_client::{create_file, delete_file, open_file};
use ams_ncm_types::ProgramId;

#[doc(alias = "MaxCheatCount")]
pub const MAX_CHEATS: usize = 0x80;

/// The longest word that turns a cheat on or off.
const MAX_TOGGLE_SIZE: usize = 7;

/// The cheats. The first one is the master cheat, which cannot be disabled.
///
/// A cheat without opcodes does not exist.
#[derive(Clone, Debug)]
pub struct CheatList {
    entries: [CheatEntry; MAX_CHEATS],
}

impl CheatList {
    pub const fn new() -> Self {
        Self {
            entries: [CheatEntry::EMPTY; MAX_CHEATS],
        }
    }

    #[doc(alias = "ResetAllCheatEntries")]
    pub fn clear(&mut self) {
        (0..MAX_CHEATS).for_each(|index| self.remove(index));
    }

    /// Removes a cheat. The index must be below [`MAX_CHEATS`].
    #[doc(alias = "ResetCheatEntry")]
    pub fn remove(&mut self, index: usize) {
        self.entries[index] = CheatEntry {
            cheat_id: index as u32,
            ..CheatEntry::EMPTY
        };
    }

    /// Returns the memory of all cheats, also of those that do not exist.
    pub fn entries(&self) -> &[CheatEntry] {
        &self.entries
    }

    /// Returns the cheats that exist.
    pub fn iter(&self) -> impl Iterator<Item = &CheatEntry> {
        self.entries.iter().filter(|entry| exists(entry))
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut CheatEntry> {
        self.entries
            .get_mut(id as usize)
            .filter(|entry| exists(entry))
    }

    pub fn set_master(&mut self, definition: &CheatDefinition) {
        self.entries[0].enabled = 1;
        self.entries[0].definition = *definition;
    }

    /// Adds a cheat and returns its ID, or returns `None` if there are too many.
    pub fn add(&mut self, definition: &CheatDefinition, is_enabled: bool) -> Option<u32> {
        let entry = self.free_entry()?;
        entry.enabled = is_enabled.into();
        entry.definition = *definition;
        Some(entry.cheat_id)
    }

    #[doc(alias = "GetFreeCheatEntry")]
    fn free_entry(&mut self) -> Option<&mut CheatEntry> {
        self.entries.iter_mut().skip(1).find(|entry| !exists(entry))
    }

    #[doc(alias = "GetCheatEntryByReadableName")]
    fn entry_by_name(&mut self, name: &[u8]) -> Option<&mut CheatEntry> {
        // A copy cuts long names at the same place.
        let mut wanted = CheatDefinition::EMPTY;
        wanted.set_name(name);
        let mut entries = self.entries.iter_mut().skip(1);
        entries.find(|entry| entry.definition.name() == wanted.name())
    }

    /// Adds the cheats of a file and enables them all or none. Returns false if there is a mistake.
    /// The cheats before it stay, but do not run.
    #[doc(alias = "ParseCheats")]
    pub fn parse(&mut self, text: &[u8], is_enabled: bool) -> bool {
        if self.parse_entries(text).is_none() {
            return false;
        }
        let (master, others) = self.entries.split_at_mut(1);
        for entry in master.iter_mut().filter(|entry| exists(entry)) {
            entry.enabled = 1;
        }
        for entry in others.iter_mut().filter(|entry| exists(entry)) {
            entry.enabled = is_enabled.into();
        }
        true
    }

    fn parse_entries(&mut self, mut text: &[u8]) -> Option<()> {
        let mut current: Option<&mut CheatDefinition> = None;
        while let Some((&first, rest)) = text.split_first() {
            text = match first {
                _ if is_space(first) => rest,
                b'[' => {
                    let (name, rest) = split_once(rest, b']')?;
                    let definition = &mut self.free_entry()?.definition;
                    definition.set_name(name);
                    current = Some(definition);
                    rest
                }
                b'{' => {
                    let (name, rest) = split_once(rest, b'}')?;
                    let entry = &mut self.entries[0];
                    if exists(entry) {
                        return None;
                    }
                    entry.definition.set_name(name);
                    current = Some(&mut entry.definition);
                    rest
                }
                _ => {
                    let (digits, rest) = text.split_first_chunk()?;
                    let definition = current.as_deref_mut()?;
                    let index = definition.num_opcodes as usize;
                    *definition.opcodes.get_mut(index)? = parse_opcode(digits)?;
                    definition.num_opcodes += 1;
                    rest
                }
            };
        }
        Some(())
    }

    /// Enables and disables cheats like a file says. Returns false if there is a mistake, but only
    /// what comes after it is lost.
    #[doc(alias = "ParseCheatToggles")]
    pub fn parse_toggles(&mut self, mut text: &[u8]) -> bool {
        while let Some((&first, rest)) = text.split_first() {
            if is_space(first) {
                text = rest;
                continue;
            }
            let Some((name, rest)) = split_once(rest, b']').filter(|_| first == b'[') else {
                return false;
            };
            // Only a file that ends right after a name may lack the word.
            let Some(start) = rest.iter().position(|&byte| !is_space(byte)) else {
                return rest.is_empty();
            };
            let rest = &rest[start..];
            let end = rest.iter().position(|&byte| is_space(byte));
            let (word, rest) = rest.split_at(end.unwrap_or(rest.len()));
            if word.len() > MAX_TOGGLE_SIZE {
                return false;
            }

            let is_one_of = |words: [&str; 3]| {
                words
                    .iter()
                    .any(|other| word.eq_ignore_ascii_case(other.as_bytes()))
            };
            // The cheat can be from another version of the program.
            if let Some(entry) = self.entry_by_name(name) {
                if is_one_of(["1", "true", "on"]) {
                    entry.enabled = 1;
                } else if is_one_of(["0", "false", "off"]) {
                    entry.enabled = 0;
                }
            }
            text = rest;
        }
        true
    }

    /// Replaces all cheats with those for a version of a program. Returns whether there is a file
    /// without mistakes.
    #[doc(alias = "LoadCheats")]
    pub fn load(
        &mut self,
        program_id: ProgramId,
        module_id: &[u8; 0x20],
        is_enabled: bool,
        buffer: &mut [u8],
    ) -> bool {
        self.clear();
        let [a, b, c, d, e, f, g, h, ..] = *module_id;
        let version = u64::from_be_bytes([a, b, c, d, e, f, g, h]);
        let path = format!("{}/{version:016x}.txt", folder(program_id));
        let Ok(file) = open_file(&path, OpenMode::READ) else {
            return false;
        };
        read_text(&file, buffer).is_some_and(|text| self.parse(text, is_enabled))
    }

    /// Enables and disables the cheats like the user did before.
    #[doc(alias = "LoadCheatToggles")]
    pub fn load_toggles(&mut self, program_id: ProgramId, buffer: &mut [u8]) -> Toggles {
        let Ok(file) = open_file(toggles_path(program_id), OpenMode::READ) else {
            return Toggles::Missing;
        };
        match read_text(&file, buffer).is_some_and(|text| self.parse_toggles(text)) {
            true => Toggles::Loaded,
            false => Toggles::Invalid,
        }
    }

    /// Writes which cheats run, so that [`Self::load_toggles`] finds it. Errors lose data, but
    /// nobody hears about them.
    #[doc(alias = "SaveCheatToggles")]
    pub fn save_toggles(&self, program_id: ProgramId) {
        let path = toggles_path(program_id);
        let _ = delete_file(&path);
        let _ = create_file(&path, 0, CreateOption::empty());
        let Ok(file) = open_file(&path, OpenMode::WRITE | OpenMode::ALLOW_APPEND) else {
            return;
        };
        let mut offset = 0;
        let mut write = |data: &[u8]| {
            if file.write(offset, data, WriteOption::FLUSH).is_ok() {
                offset += data.len() as i64;
            }
        };
        for entry in self.iter().filter(|entry| entry.cheat_id != 0) {
            write(&[b"[", entry.definition.name(), b"]\n"].concat());
            write(match entry.is_enabled() {
                true => b"true\n",
                false => b"false\n",
            });
        }
    }
}

/// What is in the file that tells which cheats run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggles {
    Loaded,
    Missing,
    Invalid,
}

const fn exists(entry: &CheatEntry) -> bool {
    entry.definition.num_opcodes != 0
}

fn folder(program_id: ProgramId) -> String {
    format!("sdmc:/atmosphere/contents/{:016x}/cheats", program_id.0)
}

fn toggles_path(program_id: ProgramId) -> String {
    format!("{}/toggles.txt", folder(program_id))
}

/// Reads a file, which must be smaller than the buffer, up to its first zero.
fn read_text<'a>(file: &impl File, buffer: &'a mut [u8]) -> Option<&'a [u8]> {
    let size = usize::try_from(file.size().ok()?).ok()?;
    let text = buffer.split_last_mut()?.1.get_mut(..size)?;
    file.read_exact(0, text).ok()?;
    text.split(|&byte| byte == 0).next()
}

/// Splits a text at the first byte that has the value, and drops that byte.
fn split_once(text: &[u8], end: u8) -> Option<(&[u8], &[u8])> {
    let position = text.iter().position(|&byte| byte == end)?;
    Some((&text[..position], &text[position + 1..]))
}

/// The characters that `isspace` accepts, one more than in `is_ascii_whitespace`.
const fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t'..=b'\r')
}

fn parse_opcode(digits: &[u8; 8]) -> Option<u32> {
    digits.iter().try_fold(0, |value, &digit| {
        Some(value << 4 | char::from(digit).to_digit(16)?)
    })
}

#[cfg(test)]
mod tests;
