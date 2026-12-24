// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_ncm_types::{ProgramId, open_enums};
use bytemuck::{Pod, Zeroable};

open_enums! {
    /// The memory that the kernel takes for a process.
    pub struct PoolPartition(u8) {
        #[doc(alias = "PoolPartition_Application")]
        APPLICATION = 0,
        #[doc(alias = "PoolPartition_Applet")]
        APPLET = 1,
        #[doc(alias = "PoolPartition_System")]
        SYSTEM = 2,
        #[doc(alias = "PoolPartition_SystemNonSecure")]
        SYSTEM_NON_SECURE = 3,
    }

    pub struct ProcessAddressSpace(u8) {
        #[doc(alias = "ProcessAddressSpace_32Bit")]
        BIT_32 = 0,
        #[doc(alias = "ProcessAddressSpace_64Bit36")]
        BIT_64_36 = 1,
        #[doc(alias = "ProcessAddressSpace_32BitNoReserved")]
        BIT_32_NO_RESERVED = 2,
        #[doc(alias = "ProcessAddressSpace_64Bit39")]
        BIT_64_39 = 3,
        #[doc(alias = "ProcessAddressSpace_64Bit42")]
        BIT_64_42 = 4,
    }
}

/// What the program asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct Aci {
    pub magic: [u8; 4],
    reserved_04: [u8; 0xC],
    pub program_id: ProgramId,
    reserved_18: [u8; 8],
    /// The place of the file access header, from the start of this header.
    pub fah_offset: u32,
    pub fah_size: u32,
    /// The place of the service access control data.
    pub sac_offset: u32,
    pub sac_size: u32,
    /// The place of the kernel capabilities.
    pub kac_offset: u32,
    pub kac_size: u32,
    reserved_38: [u8; 8],
}

impl Aci {
    #[doc(alias = "Magic")]
    pub const MAGIC: [u8; 4] = *b"ACI0";
}

bitflags::bitflags! {
    #[doc(alias = "AcidFlag")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct AcidFlags: u32 {
        #[doc(alias = "AcidFlag_Production")]
        const PRODUCTION = 1 << 0;
        #[doc(alias = "AcidFlag_UnqualifiedApproval")]
        const UNQUALIFIED_APPROVAL = 1 << 1;
        /// Before 5.0.0, instead of the pool partition.
        #[doc(alias = "AcidFlag_DeprecatedUseSecureMemory")]
        const DEPRECATED_USE_SECURE_MEMORY = 1 << 2;
        #[doc(alias = "AcidFlag_PoolPartitionMask")]
        const POOL_PARTITION_MASK = 0xF << Self::POOL_PARTITION_SHIFT;
        #[doc(alias = "AcidFlag_LoadBrowserCoreDll")]
        const LOAD_BROWSER_CORE_DLL = 1 << 7;
        const _ = !0;
    }

    #[doc(alias = "MetaFlag0")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct NpdmFlags0: u8 {
        #[doc(alias = "MetaFlag0_Is64BitInstruction")]
        const IS_64_BIT_INSTRUCTION = 1 << 0;
        #[doc(alias = "MetaFlag0_ProcessAddressSpaceMask")]
        const PROCESS_ADDRESS_SPACE_MASK = 7 << Self::PROCESS_ADDRESS_SPACE_SHIFT;
        #[doc(alias = "MetaFlag0_OptimizeMemoryAllocation")]
        const OPTIMIZE_MEMORY_ALLOCATION = 1 << 4;
        #[doc(alias = "MetaFlag0_DisableDeviceAddressSpaceMerge")]
        const DISABLE_DEVICE_ADDRESS_SPACE_MERGE = 1 << 5;
        #[doc(alias = "MetaFlag0_EnableAddressSanitizer")]
        const ENABLE_ADDRESS_SANITIZER = 1 << 6;
        #[doc(alias = "MetaFlag0_PreventCodeReads")]
        const PREVENT_CODE_READS = 1 << 7;
    }

    #[doc(alias = "MetaFlag1")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct NpdmFlags1: u8 {
        #[doc(alias = "MetaFlag1_EnableShadowStack")]
        const ENABLE_SHADOW_STACK = 1 << 0;
        const _ = !0;
    }
}

impl AcidFlags {
    #[doc(alias = "AcidFlag_PoolPartitionShift")]
    pub const POOL_PARTITION_SHIFT: u32 = 2;

    pub const fn pool_partition(self) -> PoolPartition {
        let bits = self.intersection(Self::POOL_PARTITION_MASK).bits();
        PoolPartition((bits >> Self::POOL_PARTITION_SHIFT) as u8)
    }
}

impl NpdmFlags0 {
    #[doc(alias = "MetaFlag0_ProcessAddressSpaceShift")]
    pub const PROCESS_ADDRESS_SPACE_SHIFT: u32 = 1;

    pub const fn process_address_space(self) -> ProcessAddressSpace {
        let bits = self.intersection(Self::PROCESS_ADDRESS_SPACE_MASK).bits();
        ProcessAddressSpace(bits >> Self::PROCESS_ADDRESS_SPACE_SHIFT)
    }
}

/// What the owner of the key allows a program.
#[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct Acid {
    /// Covers everything from [`Self::modulus`] on.
    pub signature: [u8; 0x100],
    /// The public key for the signature in the header of the content.
    pub modulus: [u8; 0x100],
    pub magic: [u8; 4],
    /// The size of what the signature covers.
    pub size: u32,
    pub version: u8,
    /// Other values than zero are only valid from the major version of the newest SDK on.
    pub unknown_209: u8,
    reserved_20a: [u8; 2],
    pub flags: AcidFlags,
    pub program_id_min: ProgramId,
    pub program_id_max: ProgramId,
    /// The place of the file access control data, from the start of this header.
    pub fac_offset: u32,
    pub fac_size: u32,
    /// The place of the service access control data.
    pub sac_offset: u32,
    pub sac_size: u32,
    /// The place of the kernel capabilities.
    pub kac_offset: u32,
    pub kac_size: u32,
    reserved_238: [u8; 8],
}

impl Acid {
    #[doc(alias = "Magic")]
    pub const MAGIC: [u8; 4] = *b"ACID";
}

impl fmt::Debug for Acid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Acid")
            .field("flags", &self.flags)
            .field("program_id_min", &self.program_id_min)
            .field("program_id_max", &self.program_id_max)
            .finish_non_exhaustive()
    }
}

/// The header of the file `main.npdm`, which describes a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct Npdm {
    pub magic: [u8; 4],
    pub signature_key_generation: u32,
    reserved_08: [u8; 4],
    pub flags0: NpdmFlags0,
    pub flags1: NpdmFlags1,
    pub main_thread_priority: u8,
    pub default_cpu_id: u8,
    reserved_10: [u8; 4],
    pub system_resource_size: u32,
    pub version: u32,
    pub main_thread_stack_size: u32,
    pub program_name: [u8; 0x10],
    pub product_code: [u8; 0x10],
    reserved_40: [u8; 0x30],
    pub aci_offset: u32,
    pub aci_size: u32,
    pub acid_offset: u32,
    pub acid_size: u32,
}

impl Npdm {
    #[doc(alias = "Magic")]
    pub const MAGIC: [u8; 4] = *b"META";
}

const _: () = {
    use core::mem::offset_of;

    assert!(size_of::<Aci>() == 0x40 && offset_of!(Aci, fah_offset) == 0x20);
    assert!(size_of::<Acid>() == 0x240 && offset_of!(Acid, magic) == 0x200);
    assert!(offset_of!(Acid, fac_offset) == 0x220);
    assert!(size_of::<Npdm>() == 0x80 && offset_of!(Npdm, aci_offset) == 0x70);
    assert!(offset_of!(Npdm, program_name) == 0x20);
};
