// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The modules that a program starts with.

use alloc::vec::Vec;

use ams_compression::{lz4, zstd};
use ams_crypto::Digest;
use ams_fs::{File, ReadOption};
use ams_ldr::{AcidFlags, NsoFlags, NsoHeader, Segment};
use ams_os::memory::{MEMORY_BLOCK_UNIT_SIZE, ProcessMemoryRegion};
use ams_os::{MEMORY_PAGE_SIZE, target_firmware};
use ams_results::{Result, ldr, svc};
use ams_sf::TargetFirmware;
use ams_svc::CreateProcessParameterFlag;
use ams_svc::memory_map::arm64;

use bytemuck::Zeroable;

use crate::Sha256;
use crate::code::Code;

const PAGE_SIZE: u64 = MEMORY_PAGE_SIZE as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Rtld,
    Main,
    BrowserCoreDll,
    SubSdk,
    Sdk,
}

/// All files that can be modules, in the order of their addresses.
#[doc(alias = "NsoPaths")]
const FILES: [(&str, Kind); 23] = [
    ("rtld", Kind::Rtld),
    ("main", Kind::Main),
    ("wkc0", Kind::BrowserCoreDll),
    ("wkc1", Kind::BrowserCoreDll),
    ("wkc2", Kind::BrowserCoreDll),
    ("wkc3", Kind::BrowserCoreDll),
    ("wkc4", Kind::BrowserCoreDll),
    ("wkc5", Kind::BrowserCoreDll),
    ("wkc6", Kind::BrowserCoreDll),
    ("wkc7", Kind::BrowserCoreDll),
    ("wkc8", Kind::BrowserCoreDll),
    ("wkc9", Kind::BrowserCoreDll),
    ("subsdk0", Kind::SubSdk),
    ("subsdk1", Kind::SubSdk),
    ("subsdk2", Kind::SubSdk),
    ("subsdk3", Kind::SubSdk),
    ("subsdk4", Kind::SubSdk),
    ("subsdk5", Kind::SubSdk),
    ("subsdk6", Kind::SubSdk),
    ("subsdk7", Kind::SubSdk),
    ("subsdk8", Kind::SubSdk),
    ("subsdk9", Kind::SubSdk),
    ("sdk", Kind::Sdk),
];

/// A module that the program has.
#[derive(Clone, Copy, Debug)]
pub struct Module<'a> {
    code: &'a Code,
    name: &'static str,
    kind: Kind,
    pub header: NsoHeader,
}

/// Finds the modules of a program and reads their headers.
///
/// `browser_core_dll` has the files of the system program whose modules the browsers share.
#[doc(alias = "LoadAutoLoadHeaders")]
pub fn find_modules<'a>(
    code: &'a Code,
    browser_core_dll: Option<&'a Code>,
) -> Result<Vec<Module<'a>>> {
    let mut modules = Vec::new();
    for (name, kind) in FILES {
        let code = match kind {
            Kind::BrowserCoreDll => browser_core_dll,
            _ => Some(code),
        };
        let Some((code, file)) = code.and_then(|code| Some((code, code.open_file(name).ok()?)))
        else {
            continue;
        };
        let mut header: NsoHeader = NsoHeader::zeroed();
        let bytes = bytemuck::bytes_of_mut(&mut header);
        if file.read(0, bytes, ReadOption::empty())? != size_of::<NsoHeader>() {
            return Err(ldr::INVALID_NSO);
        }
        modules.push(Module {
            code,
            name,
            kind,
            header,
        });
    }
    Ok(modules)
}

/// Checks that the modules fit together, and that their segments do not overlap.
#[doc(alias = "CheckAutoLoad")]
pub fn check_modules(modules: &[Module<'_>], acid_flags: AcidFlags) -> Result {
    let has = |kind| modules.iter().any(|module| module.kind == kind);
    let (has_rtld, has_sdk) = (has(Kind::Rtld), has(Kind::Sdk));

    let is_module_valid = |module: &Module<'_>| {
        let header = &module.header;
        let [text, read_only, read_write] = header.segments;
        let end = |segment: ams_ldr::SegmentInfo| {
            u64::from(segment.destination_offset) + u64::from(segment.size)
        };
        !header.flags.contains(NsoFlags::PREVENT_CODE_READS)
            && (!header.flags.contains(NsoFlags::USE_ZBIC_COMPRESSION)
                || module.kind == Kind::Main && has_rtld && has_sdk)
            && text.destination_offset == 0
            && u64::from(read_only.destination_offset).is_multiple_of(PAGE_SIZE)
            && u64::from(read_write.destination_offset).is_multiple_of(PAGE_SIZE)
            && end(text) <= read_only.destination_offset.into()
            && end(read_only) <= read_write.destination_offset.into()
    };
    if !has(Kind::Main) || !modules.iter().all(is_module_valid) {
        return Err(ldr::INVALID_NSO);
    }

    let has_browser_core_dll = acid_flags.contains(AcidFlags::LOAD_BROWSER_CORE_DLL);
    let is_valid = match has_rtld || has_sdk {
        true => has_rtld && !has_browser_core_dll,
        false => !(has(Kind::SubSdk) && has_browser_core_dll),
    };
    is_valid.then_some(()).ok_or(ldr::INVALID_NSO)
}

/// Where everything is in a new process.
#[doc(alias = "ProcessInfo")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub code: ProcessMemoryRegion,
    /// One region for each module.
    pub modules: Vec<ProcessMemoryRegion>,
    pub arguments: Option<ProcessMemoryRegion>,
}

impl Layout {
    /// Puts the modules one after the other, with the arguments behind the first one.
    ///
    /// `arguments_size` is the size of the memory for the arguments, if there are any. `random`
    /// returns a number from zero to its argument.
    #[doc(alias = "DecideAddressSpaceLayout")]
    pub fn new(
        modules: &[Module<'_>],
        arguments_size: Option<u64>,
        flags: CreateProcessParameterFlag,
        random: impl FnOnce(u64) -> u64,
    ) -> Result<Self> {
        let mut total_size = 0;
        let mut append = |size: u64| {
            let region = ProcessMemoryRegion {
                address: total_size,
                size: size.next_multiple_of(PAGE_SIZE),
            };
            total_size += region.size;
            region
        };
        let mut arguments = None;
        let mut regions = Vec::with_capacity(modules.len());
        for module in modules {
            let header = &module.header;
            let ends = header
                .segments
                .map(|segment| u64::from(segment.destination_offset) + u64::from(segment.size));
            let size = ends.into_iter().fold(0, u64::max) + u64::from(header.bss_size());
            if size == 0 {
                return Err(ldr::INVALID_NSO);
            }
            regions.push(append(size));
            if arguments.is_none() {
                arguments = arguments_size.map(&mut append);
            }
        }

        let (mut address, size) = address_space(flags);
        let free_size = size.checked_sub(total_size).ok_or(svc::OUT_OF_MEMORY)?;
        if flags.contains(CreateProcessParameterFlag::ENABLE_ASLR) {
            const UNIT: u64 = MEMORY_BLOCK_UNIT_SIZE as u64;
            address += random(free_size / UNIT) * UNIT;
        }
        for region in regions.iter_mut().chain(&mut arguments) {
            region.address += address;
        }
        Ok(Self {
            code: ProcessMemoryRegion {
                address,
                size: total_size,
            },
            modules: regions,
            arguments,
        })
    }
}

/// Returns the start and the size of the region for code.
fn address_space(flags: CreateProcessParameterFlag) -> (u64, u64) {
    const SMALL_32: (u64, u64) = (arm64::SMALL_MAP_32_START, arm64::SMALL_MAP_32_SIZE);
    const SMALL_36: (u64, u64) = (arm64::SMALL_MAP_36_START, arm64::SMALL_MAP_36_SIZE);

    // The first version only had two address spaces.
    if target_firmware() < TargetFirmware::V2_0_0 {
        return match flags.contains(CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_36) {
            true => SMALL_36,
            false => SMALL_32,
        };
    }
    match flags.address_space() {
        CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_36 => SMALL_36,
        CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39 => {
            (arm64::MAP_39_START, arm64::MAP_39_SIZE)
        }
        CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_42 => {
            (arm64::MAP_42_START, arm64::MAP_42_SIZE)
        }
        _ => SMALL_32,
    }
}

impl Module<'_> {
    /// Returns how much of the memory after the module has to be mapped to load it.
    ///
    /// Zstandard needs more free memory between the input and the output than LZ4, so the file goes
    /// to the end of the program. Only modules that are loaded later are there.
    pub fn map_size(&self, region: &ProcessMemoryRegion, code: &ProcessMemoryRegion) -> u64 {
        match self.header.flags.contains(NsoFlags::USE_ZBIC_COMPRESSION) {
            true => code.address + code.size - region.address,
            false => region.size,
        }
    }

    /// Reads the module, whose size is `size`, to the start of `memory`.
    ///
    /// The headers must have been [checked](check_modules).
    #[doc(alias("LoadAutoLoadModule", "CheckSegmentHash"))]
    pub fn load(&self, memory: &mut [u8], size: usize, workspace: &mut zstd::Workspace) -> Result {
        let file = self.code.open_file(self.name)?;
        for segment in Segment::ALL {
            self.load_segment(&*file, segment, memory, workspace)?;
        }

        let memory = &mut memory[..size];
        let [text, read_only, read_write] = Segment::ALL.map(|segment| self.range(segment));
        memory[text.end..read_only.start].fill(0);
        memory[read_only.end..read_write.start].fill(0);
        memory[read_write.end..].fill(0);

        let is_hash_valid = |segment: Segment| {
            !self.header.flags.checks_hash(segment)
                || Sha256::digest(&memory[self.range(segment)])
                    == self.header.segment_hashes[segment as usize]
        };
        match Segment::ALL.into_iter().all(is_hash_valid) {
            true => Ok(()),
            false => Err(ldr::INVALID_NSO),
        }
    }

    fn range(&self, segment: Segment) -> core::ops::Range<usize> {
        let segment = self.header.segment(segment);
        let start = segment.destination_offset as usize;
        start..start + segment.size as usize
    }

    #[doc(alias = "LoadAutoLoadModuleSegment")]
    fn load_segment(
        &self,
        file: &dyn File,
        segment: Segment,
        memory: &mut [u8],
        workspace: &mut zstd::Workspace,
    ) -> Result {
        let header = &self.header;
        let is_compressed = header.flags.is_compressed(segment);
        let info = header.segment(segment);
        let size = info.size as usize;
        let file_size = match is_compressed {
            true => header.compressed_sizes[segment as usize] as usize,
            false => size,
        };
        if file_size > size || i32::try_from(size).is_err() {
            return Err(ldr::INVALID_NSO);
        }

        // Compressed data are at the end of the memory until they are overwritten.
        let memory = &mut memory[info.destination_offset as usize..];
        let start = match is_compressed {
            true => memory.len() - file_size,
            false => 0,
        };
        let input = &mut memory[start..][..file_size];
        if file.read(info.file_offset.into(), input, ReadOption::empty())? != file_size {
            return Err(ldr::INVALID_NSO);
        }
        if !is_compressed {
            return Ok(());
        }
        let end = memory.len();
        let decompressed = match header.flags.contains(NsoFlags::USE_ZBIC_COMPRESSION) {
            true => zstd::decompress_in_place(memory, start, zstd::Format::Bic, workspace),
            false => lz4::decompress_in_place(memory, start..end),
        };
        match decompressed == Ok(size) {
            true => Ok(()),
            false => Err(ldr::INVALID_NSO),
        }
    }
}
