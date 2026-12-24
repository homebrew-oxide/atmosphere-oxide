// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The parts of little-endian ELF files that the packaging needs.

use crate::{Error, Result};

pub const PT_LOAD: u32 = 1;
const SHT_NOTE: u32 = 7;
const SHT_NOBITS: u32 = 8;
const SHF_ALLOC: u64 = 2;

#[derive(Clone, Copy, Debug)]
pub struct Segment {
    pub kind: u32,
    pub offset: u64,
    pub virtual_address: u64,
    pub physical_address: u64,
    pub file_size: u64,
    pub memory_size: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Section<'a> {
    pub name: &'a [u8],
    pub kind: u32,
    pub flags: u64,
    pub address: u64,
    pub offset: u64,
    pub size: u64,
}

#[derive(Debug)]
pub struct Elf<'a> {
    data: &'a [u8],
    pub segments: Vec<Segment>,
    pub sections: Vec<Section<'a>>,
}

/// A program as the KIP and NSO formats see it: code, constants and variables,
/// followed by memory that starts as zero.
#[derive(Debug)]
pub struct Program<'a> {
    pub segments: [(u32, &'a [u8]); 3],
    /// The address after the last byte of the program in memory.
    pub memory_end: u32,
}

fn bytes(data: &[u8], offset: u64, size: u64) -> Result<&[u8]> {
    offset
        .checked_add(size)
        .and_then(|end| data.get(usize::try_from(offset).ok()?..usize::try_from(end).ok()?))
        .ok_or_else(|| Error::new("the ELF file is cut off"))
}

/// An integer of up to eight bytes.
fn integer(data: &[u8], offset: u64, size: u64) -> Result<u64> {
    let mut value = [0; 8];
    value[..size as usize].copy_from_slice(bytes(data, offset, size)?);
    Ok(u64::from_le_bytes(value))
}

impl<'a> Elf<'a> {
    /// Reads a 32-bit or 64-bit file.
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        if data.get(..4) != Some(b"\x7fELF") || data.get(5) != Some(&1) {
            return Err(Error::new("not a little-endian ELF file"));
        }
        let wide = match data.get(4) {
            Some(1) => false,
            Some(2) => true,
            _ => return Err(Error::new("unknown ELF class")),
        };
        // An address or offset, whose size depends on the class.
        let word = if wide { 8 } else { 4 };
        let pick = |narrow: u64, long: u64| if wide { long } else { narrow };
        let segment_table = integer(data, pick(0x1C, 0x20), word)?;
        let section_table = integer(data, pick(0x20, 0x28), word)?;
        let segment_size = integer(data, pick(0x2A, 0x36), 2)?;
        let segment_count = integer(data, pick(0x2C, 0x38), 2)?;
        let section_size = integer(data, pick(0x2E, 0x3A), 2)?;
        let section_count = integer(data, pick(0x30, 0x3C), 2)?;
        let name_section = integer(data, pick(0x32, 0x3E), 2)?;

        let mut segments = Vec::new();
        for index in 0..segment_count {
            let header = bytes(data, segment_table + index * segment_size, segment_size)?;
            let field = |narrow, long| integer(header, pick(narrow, long), word);
            segments.push(Segment {
                kind: integer(header, 0, 4)? as u32,
                offset: field(0x04, 0x08)?,
                virtual_address: field(0x08, 0x10)?,
                physical_address: field(0x0C, 0x18)?,
                file_size: field(0x10, 0x20)?,
                memory_size: field(0x14, 0x28)?,
            });
        }

        let header = |index| bytes(data, section_table + index * section_size, section_size);
        let names = if section_count == 0 {
            &[][..]
        } else {
            let names = header(name_section)?;
            let offset = integer(names, pick(0x10, 0x18), word)?;
            let size = integer(names, pick(0x14, 0x20), word)?;
            bytes(data, offset, size)?
        };
        let mut sections = Vec::new();
        for index in 0..section_count {
            let header = header(index)?;
            let field = |narrow, long| integer(header, pick(narrow, long), word);
            let name = names.get(integer(header, 0, 4)? as usize..).unwrap_or(&[]);
            sections.push(Section {
                name: name.split(|&byte| byte == 0).next().unwrap_or(&[]),
                kind: integer(header, 4, 4)? as u32,
                flags: field(0x08, 0x08)?,
                address: field(0x0C, 0x10)?,
                offset: field(0x10, 0x18)?,
                size: field(0x14, 0x20)?,
            });
        }
        Ok(Self {
            data,
            segments,
            sections,
        })
    }

    /// The identifier that the linker put into the GNU note.
    pub fn build_id(&self) -> Option<&'a [u8]> {
        self.sections
            .iter()
            .filter(|section| section.kind == SHT_NOTE)
            .find_map(|section| {
                let note = bytes(self.data, section.offset, section.size).ok()?;
                let name_size = integer(note, 0, 4).ok()?;
                let size = integer(note, 4, 4).ok()?;
                let is_build_id =
                    integer(note, 8, 4).ok()? == 3 && bytes(note, 12, name_size).ok()? == b"GNU\0";
                is_build_id
                    .then(|| bytes(note, 12 + name_size.next_multiple_of(4), size).ok())
                    .flatten()
            })
    }

    /// The three loaded segments and the zeroed memory behind them.
    ///
    /// Some linkers put the zeroed memory into segments of its own. The
    /// devkitPro tools ignore those, which gives a program without it.
    pub fn program(&self) -> Result<Program<'a>> {
        let mut loads = self.segments.iter().filter(|s| s.kind == PT_LOAD);
        let mut segments = [(0, &[][..]); 3];
        let mut memory_end = 0;
        for segment in &mut segments {
            let load = loads
                .next()
                .ok_or_else(|| Error::new("expected three loadable segments"))?;
            let address = u32::try_from(load.virtual_address)
                .map_err(|_| Error::new("a segment is above 4 GiB"))?;
            *segment = (address, bytes(self.data, load.offset, load.file_size)?);
            memory_end = load.virtual_address.saturating_add(load.memory_size);
        }
        for load in loads {
            if load.file_size != 0 {
                return Err(Error::new("more than three segments have content"));
            }
            memory_end = memory_end.max(load.virtual_address.saturating_add(load.memory_size));
        }
        let memory_end = u32::try_from(memory_end)
            .ok()
            .filter(|&end| end <= 0xF000_0000)
            .ok_or_else(|| Error::new("the program is too large"))?;
        Ok(Program {
            segments,
            memory_end,
        })
    }

    /// The memory image from the first loaded byte on, like
    /// `objcopy -O binary`. With `zeroed`, `.bss` is part of the file.
    pub fn raw_binary(&self, zeroed: bool) -> Result<Vec<u8>> {
        let mut pieces = Vec::new();
        for section in &self.sections {
            let empty = section.kind == SHT_NOBITS;
            if section.flags & SHF_ALLOC == 0
                || section.size == 0
                || (empty && !(zeroed && section.name == b".bss"))
            {
                continue;
            }
            let load = self.segments.iter().find(|load| {
                load.kind == PT_LOAD
                    && section.address >= load.virtual_address
                    && section.address - load.virtual_address < load.memory_size
            });
            let address = load.map_or(section.address, |load| {
                load.physical_address + (section.address - load.virtual_address)
            });
            let content = if empty {
                None
            } else {
                Some(bytes(self.data, section.offset, section.size)?)
            };
            pieces.push((address, section.size, content));
        }
        let start = pieces.iter().map(|piece| piece.0).min().unwrap_or(0);
        let mut out = Vec::new();
        for (address, size, content) in pieces {
            let offset = address - start;
            let end = offset.saturating_add(size);
            if end > 0x1000_0000 {
                return Err(Error::new("the sections are too far apart for one image"));
            }
            out.resize(out.len().max(end as usize), 0);
            if let Some(content) = content {
                out[offset as usize..end as usize].copy_from_slice(content);
            }
        }
        Ok(out)
    }
}
