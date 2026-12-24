// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Collects the initial processes and builds the package 2 that starts them.

use core::ops::Range;

use ams_common::{FsVersion, TargetFirmware};
use ams_compression::blz;
use ams_exo_boot::{BOOTLOADER_VERSION, Package2Header, Package2Meta, key_generation};
use ams_exo_se::Sha256Hash;
use bytemuck::{Pod, Zeroable};

use crate::{Error, Result, fs_version};

#[doc(alias = "FsProgramId")]
pub const FS_PROGRAM_ID: u64 = 0x0100_0000_0000_0000;

/// The kernel starts no more processes than this.
const PROCESS_COUNT_MAX: usize = 80;
#[doc(alias = "KernelPayloadBase")]
const KERNEL_BASE: u32 = 0x6_0000;
#[doc(alias = "MinimumValidDataVersion")]
const PACKAGE2_VERSION: u8 = 0;
const INITIAL_PROCESSES_SIZE_MAX: usize = 12 << 20;
const PAGE_SIZE: u32 = 0x1000;

/// The start of the list of initial processes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[doc(alias = "InitialProcessBinaryHeader")]
struct ListHeader {
    magic: [u8; 4],
    size: u32,
    process_count: u32,
    reserved: u32,
}

impl ListHeader {
    const MAGIC: [u8; 4] = *b"INI1";
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
struct Segment {
    address: u32,
    size: u32,
    packed_size: u32,
    /// The affinity mask, the size of the stack or nothing.
    attribute: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[doc(alias = "InitialProcessHeader")]
struct ProcessHeader {
    magic: [u8; 4],
    name: [u8; 12],
    program_id: u64,
    version: u32,
    priority: u8,
    ideal_core: u8,
    reserved_1e: u8,
    /// The lowest three bits are set for compressed segments.
    flags: u8,
    /// Code, constants and variables.
    segments: [Segment; 3],
    bss_address: u32,
    bss_size: u32,
    padding: [u32; 10],
    capabilities: [u32; 32],
}

const _: () = {
    assert!(size_of::<ListHeader>() == 0x10);
    assert!(size_of::<ProcessHeader>() == 0x100);
    assert!(core::mem::offset_of!(ProcessHeader, segments) == 0x20);
    assert!(core::mem::offset_of!(ProcessHeader, capabilities) == 0x80);
};

impl ProcessHeader {
    const MAGIC: [u8; 4] = *b"KIP1";
}

/// Data that replaces a part of an initial process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "PatchMeta")]
pub struct Patch {
    /// The place in the uncompressed file.
    pub offset: u32,
    pub data: &'static [u8],
}

impl Patch {
    /// Returns the first segment that the patch changes, a mask of all of them,
    /// and the offset in the first one. Patches outside of the process have no
    /// effect.
    #[doc(alias = "GetPatchSegments")]
    fn place(&self, header: &ProcessHeader) -> Option<(usize, u8, usize)> {
        let start = u64::from(self.offset).checked_sub(size_of::<ProcessHeader>() as u64)?;
        let end = start + self.data.len() as u64;
        let [code, constants, variables] = header.segments.map(|segment| segment.address.into());
        let variables_end = variables + u64::from(header.segments[2].size);
        if end > variables_end {
            return None;
        }
        // The space between two segments belongs to the first one.
        let ranges = [
            code..constants,
            constants..variables,
            variables..variables_end,
        ];
        let mask = ranges.iter().enumerate().fold(0, |mask, (index, range)| {
            let is_in = start < range.end && range.start < end;
            mask | u8::from(is_in) << index
        });
        let first = mask.trailing_zeros() as usize;
        let offset = start.checked_sub(ranges.get(first)?.start)?;
        Some((first, mask, offset as usize))
    }
}

/// The file of an initial process, which has all of its segments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "InitialProcessMeta")]
pub struct Process<'a> {
    file: &'a [u8],
}

impl<'a> Process<'a> {
    /// Reads the process at the start of the data.
    pub fn first(data: &'a [u8]) -> Option<Self> {
        let header = data.get(..size_of::<ProcessHeader>())?;
        let header: ProcessHeader = bytemuck::pod_read_unaligned(header);
        if header.magic != ProcessHeader::MAGIC {
            return None;
        }
        let mut sizes = header.segments.iter().map(|segment| segment.packed_size);
        let size = sizes.try_fold(size_of::<ProcessHeader>(), |sum, size| {
            sum.checked_add(size as usize)
        })?;
        Some(Self {
            file: data.get(..size)?,
        })
    }

    /// Returns nothing if there is something else in the file.
    pub fn from_file(file: &'a [u8]) -> Option<Self> {
        Self::first(file).filter(|process| process.file.len() == file.len())
    }

    #[doc(alias = "GetInitialProcessSize")]
    pub const fn file(&self) -> &'a [u8] {
        self.file
    }

    fn header(&self) -> ProcessHeader {
        bytemuck::pod_read_unaligned(&self.file[..size_of::<ProcessHeader>()])
    }

    pub fn program_id(&self) -> u64 {
        self.header().program_id
    }

    /// Returns the segments as they are in the file.
    fn segments(&self, header: &ProcessHeader) -> [&'a [u8]; 3] {
        let mut rest = &self.file[size_of::<ProcessHeader>()..];
        header.segments.map(|segment| {
            let (segment, after) = rest.split_at(segment.packed_size as usize);
            rest = after;
            segment
        })
    }
}

/// The initial processes of the new package 2.
#[derive(Debug)]
pub struct ProcessList<'a> {
    processes: [Option<Process<'a>>; PROCESS_COUNT_MAX],
}

impl Default for ProcessList<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> ProcessList<'a> {
    pub const fn new() -> Self {
        Self {
            processes: [None; PROCESS_COUNT_MAX],
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = Process<'a>> {
        self.processes.iter().map_while(|process| *process)
    }

    /// Adds a process. If there is one with the same identifier, that one
    /// stays, so processes that replace others must come first.
    #[doc(alias = "AddInitialProcess")]
    pub fn add(&mut self, process: Process<'a>) -> Result<()> {
        if self.find(process.program_id()).is_some() {
            return Ok(());
        }
        let place = self.processes.iter_mut().find(|place| place.is_none());
        *place.ok_or(Error::TooManyKips)? = Some(process);
        Ok(())
    }

    #[doc(alias = "FindInitialProcess")]
    pub fn find(&self, program_id: u64) -> Option<Process<'a>> {
        self.iter()
            .find(|process| process.program_id() == program_id)
    }

    /// Returns the file system process. The one of the installed system goes
    /// into the list if there is none yet.
    pub fn file_system(
        &mut self,
        installed: InstalledPackage<'a>,
        firmware: TargetFirmware,
    ) -> Result<Process<'a>> {
        if let Some(process) = self.find(FS_PROGRAM_ID) {
            return Ok(process);
        }
        let list = installed.initial_processes(firmware);
        let list = list.ok_or(Error::MissingInitialProcesses)?;
        let process = find_in_list(list, FS_PROGRAM_ID).ok_or(Error::MissingFs)?;
        self.add(process)?;
        Ok(process)
    }
}

/// The decrypted package 2 of the installed system.
#[derive(Clone, Copy, Debug)]
pub struct InstalledPackage<'a> {
    kernel_size: usize,
    payloads: &'a [u8],
}

impl<'a> InstalledPackage<'a> {
    /// `payloads` is what comes after the header.
    pub fn new(header: &Package2Header, payloads: &'a [u8]) -> Self {
        Self {
            kernel_size: header.meta.payload_sizes[0] as usize,
            payloads,
        }
    }

    fn word(&self, index: usize) -> Option<u32> {
        let bytes = self.payloads.get(index.checked_mul(4)?..)?;
        Some(u32::from_le_bytes(*bytes.first_chunk()?))
    }

    /// Returns what starts with the list, if there is one at the offset.
    fn list_at(&self, offset: usize) -> Option<&'a [u8]> {
        let list = self.payloads.get(offset..)?;
        list.starts_with(&ListHeader::MAGIC).then_some(list)
    }

    /// The list is a payload of its own at first. Since 8.0.0 it is a part of
    /// the kernel, which has its offset near the start.
    #[doc(alias = "FindInitialProcessBinary")]
    fn initial_processes(&self, firmware: TargetFirmware) -> Option<&'a [u8]> {
        const SEARCH_COUNT: usize = 0x1000 / 4;

        if firmware >= TargetFirmware::V17_0_0 {
            let entry = (self.word(0)? & 0xFF_FFFF) as usize;
            (entry..entry + SEARCH_COUNT).find_map(|index| {
                let offset = (index as u32 * 4).wrapping_add(self.word(index)?) as usize;
                let is_offset = self.word(index + 1)? == 0 && offset <= self.kernel_size;
                self.list_at(offset).filter(|_| is_offset)
            })
        } else if firmware >= TargetFirmware::V8_0_0 {
            (0..SEARCH_COUNT).find_map(|index| {
                let offset = self.word(index + 8)? as usize;
                let is_offset = self.word(index)? == 0 && offset <= self.kernel_size;
                self.list_at(offset).filter(|_| is_offset)
            })
        } else {
            self.list_at(self.kernel_size)
        }
    }
}

#[doc(alias = "FindInitialProcessInBinary")]
fn find_in_list(list: &[u8], program_id: u64) -> Option<Process<'_>> {
    let (header, mut processes) = list.split_at_checked(size_of::<ListHeader>())?;
    let header: ListHeader = bytemuck::pod_read_unaligned(header);
    for _ in 0..header.process_count {
        let process = Process::first(processes)?;
        if process.program_id() == program_id {
            return Some(process);
        }
        processes = &processes[process.file.len()..];
    }
    None
}

/// The changes to the file system process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileSystemChanges<'a> {
    /// Nothing if the process is not a known one.
    pub version: Option<FsVersion>,
    patches: &'static [Patch],
    emummc: Option<Process<'a>>,
}

impl<'a> FileSystemChanges<'a> {
    /// Decides what to change. `hash` is that of the file, and `emummc` is the
    /// program that goes into the process if there is an emuMMC.
    pub fn new(
        hash: &Sha256Hash,
        emummc: Option<Process<'a>>,
        keep_game_card_firmware: bool,
    ) -> Result<Self> {
        let version = fs_version::identify(hash);
        if version.is_none() && (emummc.is_some() || keep_game_card_firmware) {
            return Err(Error::UnknownFs);
        }
        let patches = match version {
            Some(version) if keep_game_card_firmware => fs_version::game_card_patches(version),
            _ => &[],
        };
        Ok(Self {
            version,
            patches,
            emummc,
        })
    }

    /// The number that the secure monitor gives to the emuMMC program.
    pub fn version_number(&self) -> u32 {
        let version = self.version.map(|version| version as u32);
        version.unwrap_or(FsVersion::ALL.len() as u32)
    }
}

/// The memory for the new package.
struct Output<'a> {
    data: &'a mut [u8],
    len: usize,
}

impl Output<'_> {
    /// Makes room for more bytes and fills it with zeros.
    fn reserve(&mut self, size: usize) -> Result<Range<usize>> {
        let start = self.len;
        let end = start.checked_add(size).ok_or(Error::Package2TooBig)?;
        let new = self.data.get_mut(start..end).ok_or(Error::Package2TooBig)?;
        new.fill(0);
        self.len = end;
        Ok(start..end)
    }

    fn append(&mut self, data: &[u8]) -> Result<Range<usize>> {
        let range = self.reserve(data.len())?;
        self.data[range.clone()].copy_from_slice(data);
        Ok(range)
    }
}

/// Builds the package 2 that the secure monitor starts, and returns its size.
///
/// It has only the kernel and the initial processes, and it is not encrypted.
#[doc(alias = "RebuildPackage2")]
pub fn build_package2(
    output: &mut [u8],
    mesosphere: &[u8],
    processes: &ProcessList<'_>,
    changes: &FileSystemChanges<'_>,
    firmware: TargetFirmware,
) -> Result<usize> {
    let mut output = Output {
        data: output,
        len: 0,
    };
    let header_range = output.reserve(size_of::<Package2Header>())?;
    let kernel = output.append(mesosphere)?;
    set_list_offset(&mut output.data[kernel.clone()])?;

    let list = output.reserve(size_of::<ListHeader>())?;
    let mut process_count = 0;
    for process in processes.iter() {
        if process.program_id() == FS_PROGRAM_ID {
            append_file_system(&mut output, process, changes, firmware)?;
        } else {
            output.append(process.file)?;
        }
        process_count += 1;
    }
    let list_size = output.len - list.start;
    if list_size > INITIAL_PROCESSES_SIZE_MAX {
        return Err(Error::InitialProcessesTooBig(list_size));
    }
    let list_header = ListHeader {
        magic: ListHeader::MAGIC,
        size: list_size as u32,
        process_count,
        reserved: 0,
    };
    output.data[list].copy_from_slice(bytemuck::bytes_of(&list_header));

    let payload_size = output.len - kernel.start;
    output.reserve(payload_size.next_multiple_of(0x10) - payload_size)?;
    let size = output.len;
    let mut iv = [0; 16];
    iv[..4].copy_from_slice(&(size as u32).to_le_bytes());
    iv[4] = key_generation::CURRENT as u8;
    let mut meta = Package2Meta::with_header_iv(iv);
    meta.magic = Package2Meta::MAGIC;
    meta.entrypoint = KERNEL_BASE;
    meta.package2_version = PACKAGE2_VERSION;
    meta.bootloader_version = BOOTLOADER_VERSION;
    meta.payload_sizes[0] = (size - kernel.start) as u32;
    meta.payload_offsets[0] = KERNEL_BASE;
    let header = Package2Header {
        signature: [0; 0x100],
        meta,
    };
    output.data[header_range].copy_from_slice(bytemuck::bytes_of(&header));
    Ok(size)
}

/// Tells the kernel loader where the initial processes are, which is right
/// after the kernel.
fn set_list_offset(kernel: &mut [u8]) -> Result<()> {
    let size = kernel.len();
    let (place, base) = match kernel.get(4..8) {
        Some(b"MSS0") => (8, 0),
        Some(b"MSS1") => {
            let place = kernel.get(8..).and_then(<[u8]>::first_chunk);
            let place = u32::from_le_bytes(*place.ok_or(Error::InvalidMesosphere)?) as usize;
            // This layout counts from the place of the offset.
            (place, place)
        }
        _ => return Err(Error::UnknownMesosphere),
    };
    let target = kernel.get_mut(place..).and_then(<[u8]>::first_chunk_mut);
    *target.ok_or(Error::InvalidMesosphere)? = ((size - base) as u64).to_le_bytes();
    Ok(())
}

/// Adds the file system process with its changes.
fn append_file_system(
    output: &mut Output<'_>,
    process: Process<'_>,
    changes: &FileSystemChanges<'_>,
    firmware: TargetFirmware,
) -> Result<()> {
    let source = process.header();
    let mut header = source;
    // The emuMMC program hooks functions in the code.
    let mut plain_segments = u8::from(changes.emummc.is_some());
    for (_, mask, _) in changes
        .patches
        .iter()
        .filter_map(|patch| patch.place(&source))
    {
        plain_segments |= mask;
    }

    let header_range = output.reserve(size_of::<ProcessHeader>())?;
    let added = match changes.emummc {
        Some(emummc) => append_emummc(output, emummc, &mut header, firmware)?,
        None => 0,
    };
    let mut segments = [const { 0..0 }; 3];
    for (index, data) in process.segments(&source).into_iter().enumerate() {
        let mut range = output.append(data)?;
        if plain_segments & source.flags & 1 << index != 0 {
            let segment = &mut header.segments[index];
            let missing = (segment.size as usize)
                .checked_sub(data.len())
                .ok_or(Error::DamagedFs)?;
            range.end = output.reserve(missing)?.end;
            let size = blz::decompress_in_place(&mut output.data[range.clone()], data.len());
            if size != Ok(range.len()) {
                return Err(Error::DamagedFs);
            }
            segment.packed_size = segment.size;
        }
        segments[index] = range;
    }
    for patch in changes.patches {
        let Some((segment, _, offset)) = patch.place(&source) else {
            continue;
        };
        output.data[segments[segment].clone()]
            .get_mut(offset..)
            .and_then(|segment| segment.get_mut(..patch.data.len()))
            .ok_or(Error::DamagedFs)?
            .copy_from_slice(patch.data);
    }

    // The emuMMC program is a part of the code from now on.
    let code = &mut header.segments[0];
    for size in [&mut code.size, &mut code.packed_size] {
        *size = size.checked_add(added).ok_or(Error::DamagedFs)?;
    }
    header.flags &= !plain_segments;
    output.data[header_range].copy_from_slice(bytemuck::bytes_of(&header));
    Ok(())
}

/// Adds the emuMMC program, which comes before the code of the process, and
/// returns its size.
fn append_emummc(
    output: &mut Output<'_>,
    emummc: Process<'_>,
    header: &mut ProcessHeader,
    firmware: TargetFirmware,
) -> Result<u32> {
    /// Maps the registers of the power controller.
    const MAP_PMC: u32 = 0x0700_0E7F;
    const UNUSED: u32 = u32::MAX;

    let source = emummc.header();
    let is_packed = source.flags & 7 != 0;
    let size = source.bss_address.checked_add(source.bss_size);
    let size = size.filter(|size| !is_packed && size.is_multiple_of(PAGE_SIZE));
    let size = size.ok_or(Error::InvalidEmummcKip)?;
    let range = output.reserve(size as usize)?;
    let program = &mut output.data[range];
    for (segment, data) in source.segments.iter().zip(emummc.segments(&source)) {
        program
            .get_mut(segment.address as usize..)
            .and_then(|program| program.get_mut(..data.len()))
            .ok_or(Error::InvalidEmummcKip)?
            .copy_from_slice(data);
    }

    header.capabilities = source.capabilities;
    if firmware <= TargetFirmware::V1_0_0 {
        // This version has no call of the secure monitor for these registers.
        let mut capabilities = header.capabilities.iter_mut();
        if let Some(unused) = capabilities.find(|capability| **capability == UNUSED) {
            *unused = MAP_PMC;
        }
    }
    let [_, constants, variables] = &mut header.segments;
    for address in [
        &mut constants.address,
        &mut variables.address,
        &mut header.bss_address,
    ] {
        *address = address.checked_add(size).ok_or(Error::DamagedFs)?;
    }
    Ok(size)
}

#[cfg(test)]
mod tests;
