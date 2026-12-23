// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::mem::offset_of;

use ams_ncm_types::{ProgramId, open_enums};
use bytemuck::{Pod, Zeroable};

open_enums! {
    /// Who uses the modules in a list.
    pub struct NrrKind(u8) {
        #[doc(alias = "NrrKind_User")]
        USER = 0,
        #[doc(alias = "NrrKind_JitPlugin")]
        JIT_PLUGIN = 1,
    }
}

impl NrrKind {
    #[doc(alias = "NrrKind_Count")]
    pub const COUNT: u8 = 2;
}

/// A hash over the contents of a module, which names it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
#[repr(transparent)]
pub struct ModuleId(pub [u8; 0x20]);

impl ModuleId {
    #[doc(alias = "ModuleIdSize")]
    pub const SIZE: usize = size_of::<Self>();
}

/// Allows a key to sign lists for some programs.
#[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NrrCertification {
    pub program_id_mask: u64,
    pub program_id_pattern: u64,
    reserved_10: [u8; 0x10],
    /// The modulus for [`NrrHeader::signature`].
    #[doc(alias = "GetCertificationModulus")]
    pub public_key: [u8; 0x100],
    /// Covers everything before.
    #[doc(alias = "GetCertificationSignature")]
    pub signature: [u8; 0x100],
}

impl NrrCertification {
    #[doc(alias = "RsaKeySize")]
    pub const RSA_KEY_SIZE: usize = 0x100;
    #[doc(alias = "SignedSize")]
    pub const SIGNED_SIZE: usize = 0x120;

    #[doc(alias = "GetCertificationSignedArea")]
    pub fn signed_area(&self) -> &[u8] {
        &bytemuck::bytes_of(self)[..Self::SIGNED_SIZE]
    }
}

impl fmt::Debug for NrrCertification {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NrrCertification")
            .field("program_id_mask", &self.program_id_mask)
            .field("program_id_pattern", &self.program_id_pattern)
            .finish_non_exhaustive()
    }
}

/// The header of a list with the hashes of the modules that a program may load.
#[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NrrHeader {
    pub magic: [u8; 4],
    pub key_generation: u32,
    reserved_08: [u8; 8],
    pub certification: NrrCertification,
    /// Covers everything from [`Self::program_id`] on.
    pub signature: [u8; 0x100],
    pub program_id: ProgramId,
    pub size: u32,
    /// Only since 7.0.0.
    pub kind: NrrKind,
    reserved_33d: [u8; 3],
    #[doc(alias = "GetHashesOffset")]
    pub hashes_offset: u32,
    #[doc(alias = "GetNumHashes")]
    pub hash_count: u32,
    reserved_348: [u8; 8],
}

impl NrrHeader {
    #[doc(alias = "Signature")]
    pub const MAGIC: [u8; 4] = *b"NRR0";

    #[doc(alias = "GetSignedAreaOffset")]
    pub const SIGNED_AREA_OFFSET: usize = offset_of!(Self, program_id);

    pub fn is_program_id_valid(&self) -> bool {
        self.program_id.0 & self.certification.program_id_mask
            == self.certification.program_id_pattern
    }
}

impl fmt::Debug for NrrHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NrrHeader")
            .field("program_id", &self.program_id)
            .field("size", &self.size)
            .field("kind", &self.kind)
            .field("hash_count", &self.hash_count)
            .finish_non_exhaustive()
    }
}

/// The start of every module, which tells the place of its [`ModuleHeader`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ModuleHeaderLocation {
    pub version: u32,
    /// The distance to the header from the start of the module.
    pub header_offset: u32,
    pub version_offset: u32,
}

/// The places of the parts of a module, each as the distance from this header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ModuleHeader {
    pub magic: [u8; 4],
    #[doc(alias = "GetDynamicOffset")]
    pub dynamic_offset: u32,
    #[doc(alias = "GetBssStartAddress")]
    pub bss_start_offset: u32,
    #[doc(alias = "GetBssEndAddress")]
    pub bss_end_offset: u32,
    pub exception_info_start_offset: u32,
    pub exception_info_end_offset: u32,
    #[doc(alias = "GetModuleOffset")]
    pub module_offset: u32,
    // The rest exists since 19.0.0.
    pub relro_start_offset: u32,
    pub full_relro_end_offset: u32,
    pub nx_debug_link_start_offset: u32,
    pub nx_debug_link_end_offset: u32,
    pub note_gnu_build_id_start_offset: u32,
    pub note_gnu_build_id_end_offset: u32,
}

impl ModuleHeader {
    #[doc(alias("ModuleHeaderVersion", "CheckModuleHeaderSignature"))]
    pub const MAGIC: [u8; 4] = *b"MOD0";
}

/// The start of an NRO, where the code begins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct RocrtHeader {
    pub module_header_location: ModuleHeaderLocation,
    reserved: u32,
}

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct NroFlags: u32 {
        #[doc(alias = "FlagAlignedHeader")]
        const ALIGNED_HEADER = 1;
        #[doc(alias = "FlagCompress")]
        const COMPRESS = 2;
        const _ = !0;
    }
}

/// The header of a module that a program loads while it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NroHeader {
    pub rocrt: RocrtHeader,
    pub magic: [u8; 4],
    pub version: u32,
    pub size: u32,
    pub flags: NroFlags,
    pub text_offset: u32,
    pub text_size: u32,
    pub ro_offset: u32,
    pub ro_size: u32,
    pub rw_offset: u32,
    pub rw_size: u32,
    pub bss_size: u32,
    /// Only since 23.0.0.
    pub additional_header_offset: u32,
    pub module_id: ModuleId,
    pub dso_handle_offset: u32,
    reserved_64: u32,
    pub embedded_offset: u32,
    pub embedded_size: u32,
    pub dyn_str_offset: u32,
    pub dyn_str_size: u32,
    pub dyn_sym_offset: u32,
    pub dyn_sym_size: u32,
}

impl NroHeader {
    #[doc(alias = "Signature")]
    pub const MAGIC: [u8; 4] = *b"NRO0";
}

/// More about a compressed NRO, since 23.0.0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct AdditionalNroHeader {
    pub magic: [u8; 4],
    reserved_04: [u8; 0xC],
    pub compressed_size: u32,
    reserved_14: u32,
    pub hash_size: u32,
    pub hash_offset: u32,
    reserved_20: [u8; 0x40],
    pub hash: [u8; 0x20],
}

impl AdditionalNroHeader {
    #[doc(alias = "Signature")]
    pub const MAGIC: [u8; 4] = *b"NRA0";
}

const _: () = {
    assert!(
        size_of::<NrrCertification>()
            == NrrCertification::RSA_KEY_SIZE + NrrCertification::SIGNED_SIZE
    );
    assert!(offset_of!(NrrCertification, signature) == NrrCertification::SIGNED_SIZE);
    assert!(size_of::<NrrHeader>() == 0x350 && NrrHeader::SIGNED_AREA_OFFSET == 0x330);
    assert!(size_of::<ModuleHeader>() == 0x34);
    assert!(size_of::<RocrtHeader>() == 0x10);
    assert!(size_of::<NroHeader>() == 0x80 && offset_of!(NroHeader, module_id) == 0x40);
    assert!(size_of::<AdditionalNroHeader>() == 0x80);
};
