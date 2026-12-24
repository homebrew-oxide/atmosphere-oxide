// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::mem::offset_of;

use ams_ncm_types::ProgramId;
use ams_sf::values;
use bytemuck::{Pod, Zeroable};

/// The most opcodes of one cheat.
pub const MAX_OPCODES: usize = 0x100;

const NAME_SIZE: usize = 0x40;

/// A part of the address space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct MemoryRegionExtents {
    pub base: u64,
    pub size: u64,
}

/// The application that cheats work on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct CheatProcessMetadata {
    pub process_id: u64,
    pub program_id: ProgramId,
    pub main_nso_extents: MemoryRegionExtents,
    pub heap_extents: MemoryRegionExtents,
    pub alias_extents: MemoryRegionExtents,
    pub aslr_extents: MemoryRegionExtents,
    pub main_nso_module_id: [u8; 0x20],
}

impl CheatProcessMetadata {
    pub const EMPTY: Self = {
        const NONE: MemoryRegionExtents = MemoryRegionExtents { base: 0, size: 0 };
        Self {
            process_id: 0,
            program_id: ProgramId::INVALID,
            main_nso_extents: NONE,
            heap_extents: NONE,
            alias_extents: NONE,
            aslr_extents: NONE,
            main_nso_module_id: [0; 0x20],
        }
    };
}

/// The name and the program of a cheat.
#[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct CheatDefinition {
    /// The name with a zero at the end.
    pub readable_name: [u8; NAME_SIZE],
    pub num_opcodes: u32,
    pub opcodes: [u32; MAX_OPCODES],
}

impl CheatDefinition {
    pub const EMPTY: Self = Self {
        readable_name: [0; NAME_SIZE],
        num_opcodes: 0,
        opcodes: [0; MAX_OPCODES],
    };

    /// Creates a cheat. Returns `None` if there are too many opcodes. A name that is too long is
    /// cut.
    pub fn new(name: &[u8], opcodes: &[u32]) -> Option<Self> {
        let mut cheat = Self::EMPTY;
        cheat
            .opcodes
            .get_mut(..opcodes.len())?
            .copy_from_slice(opcodes);
        cheat.num_opcodes = opcodes.len() as u32;
        cheat.set_name(name);
        Some(cheat)
    }

    /// Returns the name up to its first zero.
    pub fn name(&self) -> &[u8] {
        let name = &self.readable_name;
        name.split(|&byte| byte == 0).next().unwrap_or(name)
    }

    /// Replaces the name and cuts it if it is too long.
    pub fn set_name(&mut self, name: &[u8]) {
        let size = name.len().min(NAME_SIZE - 1);
        self.readable_name = [0; NAME_SIZE];
        self.readable_name[..size].copy_from_slice(&name[..size]);
    }

    /// Returns the program. A count that is too large ends it at the last opcode.
    pub fn program(&self) -> &[u32] {
        &self.opcodes[..MAX_OPCODES.min(self.num_opcodes as usize)]
    }
}

impl Default for CheatDefinition {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl fmt::Debug for CheatDefinition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CheatDefinition")
            .field("name", &self.name().escape_ascii())
            .field("program", &self.program())
            .finish()
    }
}

/// A cheat that the service knows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct CheatEntry {
    /// Not zero if the cheat runs.
    pub enabled: u8,
    #[doc(hidden)]
    pub reserved: [u8; 3],
    pub cheat_id: u32,
    pub definition: CheatDefinition,
}

impl CheatEntry {
    pub const EMPTY: Self = Self {
        enabled: 0,
        reserved: [0; 3],
        cheat_id: 0,
        definition: CheatDefinition::EMPTY,
    };

    pub const fn is_enabled(&self) -> bool {
        self.enabled != 0
    }
}

/// What a frozen address always contains.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FrozenAddressValue {
    pub value: u64,
    /// The number of bytes: 1, 2, 4 or 8.
    pub width: u8,
    #[doc(hidden)]
    pub reserved: [u8; 7],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FrozenAddressEntry {
    pub address: u64,
    pub value: FrozenAddressValue,
}

impl FrozenAddressEntry {
    pub const fn new(address: u64, value: u64, width: u8) -> Self {
        Self {
            address,
            value: FrozenAddressValue {
                value,
                width,
                reserved: [0; 7],
            },
        }
    }
}

const _: () = {
    assert!(size_of::<CheatProcessMetadata>() == 0x70);
    assert!(offset_of!(CheatProcessMetadata, main_nso_module_id) == 0x50);
    assert!(size_of::<CheatDefinition>() == 0x444);
    assert!(offset_of!(CheatDefinition, opcodes) == 0x44);
    assert!(size_of::<CheatEntry>() == 0x44C);
    assert!(offset_of!(CheatEntry, definition) == 8);
    assert!(size_of::<FrozenAddressValue>() == 0x10);
    assert!(size_of::<FrozenAddressEntry>() == 0x18);
};

values!(CheatProcessMetadata, FrozenAddressEntry);
