// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use bytemuck::{Pod, Zeroable};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemorySize {
    Size4Gb = 0,
    Size6Gb = 1,
    Size8Gb = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryArrange {
    Normal = 1,
    AppletDev = 2,
    SystemDev = 3,
}

/// How much memory the console has and how the kernel splits it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryMode(pub u8);

impl MemoryMode {
    #[doc(alias = "MemoryMode_Auto")]
    pub const AUTO: Self = Self(0);
    #[doc(alias = "MemoryMode_4GB")]
    pub const NORMAL_4GB: Self = Self::new(MemorySize::Size4Gb, MemoryArrange::Normal);
    #[doc(alias = "MemoryMode_4GBAppletDev")]
    pub const APPLET_DEV_4GB: Self = Self::new(MemorySize::Size4Gb, MemoryArrange::AppletDev);
    #[doc(alias = "MemoryMode_4GBSystemDev")]
    pub const SYSTEM_DEV_4GB: Self = Self::new(MemorySize::Size4Gb, MemoryArrange::SystemDev);
    #[doc(alias = "MemoryMode_6GB")]
    pub const NORMAL_6GB: Self = Self::new(MemorySize::Size6Gb, MemoryArrange::Normal);
    #[doc(alias = "MemoryMode_6GBAppletDev")]
    pub const APPLET_DEV_6GB: Self = Self::new(MemorySize::Size6Gb, MemoryArrange::AppletDev);
    #[doc(alias = "MemoryMode_8GB")]
    pub const NORMAL_8GB: Self = Self::new(MemorySize::Size8Gb, MemoryArrange::Normal);

    #[doc(alias = "MakeMemoryMode")]
    pub const fn new(size: MemorySize, arrange: MemoryArrange) -> Self {
        Self((size as u8) << 4 | arrange as u8)
    }

    /// Returns the bits for the size, which can have no [`MemorySize`].
    #[doc(alias = "GetMemorySize")]
    pub const fn size_bits(self) -> u8 {
        self.0 >> 4
    }

    /// Returns the bits for the arrangement, which can have no
    /// [`MemoryArrange`].
    #[doc(alias = "GetMemoryArrange")]
    pub const fn arrange_bits(self) -> u8 {
        self.0 & 0xF
    }
}

/// The part of the boot configuration that has no signature.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct BootConfigData {
    pub version: u64,
    pub reserved_08: u32,
    pub reserved_0c: u32,
    pub flags1: [u8; 0x10],
    pub flags0: [u8; 0x10],
    initial_tsc_value: u64,
    pub padding_38: [u8; 0x38],
    pub unknown_70: u64,
    pub padding_78: [u8; 0x200 - 0x78],
}

const _: () = assert!(size_of::<BootConfigData>() == 0x200);

impl BootConfigData {
    pub const fn is_development_function_enabled(&self) -> bool {
        self.flags1[0] & 1 << 1 != 0
    }

    #[doc(alias = "IsSErrorDebugEnabled")]
    pub const fn is_serror_debug_enabled(&self) -> bool {
        self.flags1[0] & 1 << 2 != 0
    }

    #[doc(alias = "GetKernelFlags0")]
    pub const fn kernel_flags0(&self) -> u8 {
        self.flags0[1]
    }

    #[doc(alias = "GetKernelFlags1")]
    pub const fn kernel_flags1(&self) -> u8 {
        self.flags1[0]
    }

    #[doc(alias = "GetMemoryMode")]
    pub const fn memory_mode(&self) -> MemoryMode {
        MemoryMode(self.flags0[3])
    }

    /// Returns the start value of the system counter, or zero if the
    /// configuration has none.
    #[doc(alias = "GetInitialTscValue")]
    pub const fn initial_tsc_value(&self) -> u64 {
        if self.flags0[4] & 1 != 0 {
            self.initial_tsc_value
        } else {
            0
        }
    }
}

/// The part of the boot configuration that has a signature, for one console.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct BootConfigSignedData {
    pub version: u64,
    pub flags: u8,
    pub reserved_09: [u8; 7],
    pub ecid: [u8; 0x10],
    pub flags1: [u8; 0x10],
    pub flags0: [u8; 0x10],
    pub padding_40: [u8; 0xC0],
}

const _: () = assert!(size_of::<BootConfigSignedData>() == 0x100);

impl BootConfigSignedData {
    pub const fn is_package2_encryption_disabled(&self) -> bool {
        self.flags & 1 << 0 != 0
    }

    pub const fn is_package2_signature_verification_disabled(&self) -> bool {
        self.flags & 1 << 1 != 0
    }

    pub const fn is_program_verification_disabled(&self) -> bool {
        self.flags1[0] & 1 << 0 != 0
    }

    pub const fn disable_package2_encryption(&mut self) {
        self.flags |= 1 << 0;
    }

    pub const fn disable_package2_signature_verification(&mut self) {
        self.flags |= 1 << 1;
    }
}

/// The boot configuration from the first partition of the eMMC. Retail
/// consoles use an empty one.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct BootConfig {
    pub data: BootConfigData,
    pub signature: [u8; 0x100],
    pub signed_data: BootConfigSignedData,
}

const _: () = assert!(size_of::<BootConfig>() == 0x400);
