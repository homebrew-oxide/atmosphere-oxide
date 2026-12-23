// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_sf::values;
use bytemuck::{Pod, Zeroable};

/// The name of a service. Zeros fill the rest.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
#[repr(transparent)]
pub struct ServiceName(pub [u8; ServiceName::MAX_LEN]);

impl ServiceName {
    #[doc(alias = "MaxLength")]
    pub const MAX_LEN: usize = 8;

    /// The empty name, which no service has.
    #[doc(alias = "InvalidServiceName")]
    pub const INVALID: Self = Self([0; Self::MAX_LEN]);

    /// Makes a name out of the first eight bytes of `name`.
    #[doc(alias = "Encode")]
    pub const fn new(name: &str) -> Self {
        let bytes = name.as_bytes();
        let mut encoded = [0; Self::MAX_LEN];
        let mut index = 0;
        while index < bytes.len() && index < Self::MAX_LEN {
            encoded[index] = bytes[index];
            index += 1;
        }
        Self(encoded)
    }
}

impl fmt::Debug for ServiceName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let len = self
            .0
            .iter()
            .rposition(|&byte| byte != 0)
            .map_or(0, |last| last + 1);
        write!(f, "\"{}\"", self.0[..len].escape_ascii())
    }
}

bitflags::bitflags! {
    /// What the loader does differently for a program.
    #[doc(alias = "OverrideStatusFlag")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct OverrideFlags: u64 {
        /// The program is the homebrew loader.
        #[doc(alias = "OverrideStatusFlag_Hbl")]
        const HBL = 1 << 0;
        #[doc(alias = "OverrideStatusFlag_ProgramSpecific")]
        const PROGRAM_SPECIFIC = 1 << 1;
        #[doc(alias = "OverrideStatusFlag_CheatEnabled")]
        const CHEAT_ENABLED = 1 << 2;
        /// The address space in the form of `CreateProcessFlag`, but only its two lower bits.
        #[doc(alias = "OverrideStatusFlag_AddressSpaceMask")]
        const ADDRESS_SPACE_MASK = 3 << Self::ADDRESS_SPACE_SHIFT;
        #[doc(alias = "OverrideStatusFlag_AddressSpace64Bit36")]
        const ADDRESS_SPACE_64_BIT_36 = 1 << Self::ADDRESS_SPACE_SHIFT;
        #[doc(alias = "OverrideStatusFlag_AddressSpace32BitNoReserved")]
        const ADDRESS_SPACE_32_BIT_NO_RESERVED = 2 << Self::ADDRESS_SPACE_SHIFT;
        #[doc(alias = "OverrideStatusFlag_AddressSpace64Bit39")]
        const ADDRESS_SPACE_64_BIT_39 = 3 << Self::ADDRESS_SPACE_SHIFT;
        const _ = !0;
    }
}

impl OverrideFlags {
    #[doc(alias = "OverrideStatusFlag_AddressSpaceShift")]
    pub const ADDRESS_SPACE_SHIFT: u32 = 3;
}

/// What the user or the settings change about a program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct OverrideStatus {
    /// The buttons that were down when the program started.
    pub keys_held: u64,
    pub flags: OverrideFlags,
}

impl OverrideStatus {
    pub const fn is_hbl(self) -> bool {
        self.flags.contains(OverrideFlags::HBL)
    }

    pub const fn is_program_specific(self) -> bool {
        self.flags.contains(OverrideFlags::PROGRAM_SPECIFIC)
    }

    pub const fn is_cheat_enabled(self) -> bool {
        self.flags.contains(OverrideFlags::CHEAT_ENABLED)
    }

    #[doc(alias = "GetOverrideAddressSpaceFlags")]
    pub const fn address_space(self) -> OverrideFlags {
        self.flags.intersection(OverrideFlags::ADDRESS_SPACE_MASK)
    }

    pub const fn has_override_address_space(self) -> bool {
        self.is_hbl() && !self.address_space().is_empty()
    }
}

/// A client whose session goes through a program in the middle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct MitmProcessInfo {
    pub process_id: u64,
    pub program_id: u64,
    pub override_status: OverrideStatus,
}

const _: () = assert!(size_of::<OverrideStatus>() == 0x10);
const _: () = assert!(size_of::<MitmProcessInfo>() == 0x20);

values!(ServiceName, OverrideStatus, MitmProcessInfo);
