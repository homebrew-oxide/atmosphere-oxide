// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The file `main.npdm`, which describes a program.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use ams_crypto::{Digest, RsaKey, pss};
use ams_fs::{CodeVerificationData, File, try_buffer};
use ams_ldr::{
    Aci, Acid, AcidFlags, Npdm, NpdmFlags0, ProcessAddressSpace, ProgramInfo, ProgramInfoFlags,
};
use ams_ncm_types::{ProgramId, ProgramLocation, StorageId};
use ams_os::target_firmware;
use ams_results::{Result, fs, ldr};
use ams_sf::TargetFirmware;
use ams_sm::{OverrideFlags, OverrideStatus};
use ams_svc::KernelVersion;
use bytemuck::{Pod, Zeroable};

use crate::code::Code;
use crate::{Sha256, capabilities};

/// The largest file.
#[doc(alias = "MetaCacheBufferSize")]
const SIZE_MAX: usize = 0x8000;

const EXPONENT: [u8; 3] = [1, 0, 1];

type Modulus = [u8; 0x100];

/// The moduli of the keys that sign access control data, one for each key generation.
///
/// They are not part of the source code. Since 10.0.0 the programs of the system and applications
/// only start without them if [`Policy::is_verification_enabled`] is off.
#[derive(Clone, Copy)]
pub struct AcidModuli {
    #[doc(alias = "NxAcidSignatureKeyModulusProd")]
    pub retail: [Option<Modulus>; 2],
    #[doc(alias = "NxAcidSignatureKeyModulusDev")]
    pub development: [Option<Modulus>; 2],
}

impl fmt::Debug for AcidModuli {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcidModuli").finish_non_exhaustive()
    }
}

/// What the loader demands from programs.
#[derive(Clone, Copy, Debug)]
pub struct Policy<'a> {
    pub moduli: &'a AcidModuli,
    /// Whether the console is one for developers.
    #[doc(alias = "IsDevelopmentForAcidProductionCheck")]
    #[doc(alias = "IsDevelopmentForAcidSignatureCheck")]
    pub is_development: bool,
    #[doc(alias = "IsEnabledProgramVerification")]
    pub is_verification_enabled: bool,
}

/// A checked file.
pub struct Meta {
    data: Vec<u8>,
    pub npdm: Npdm,
    pub acid: Acid,
    pub aci: Aci,
    /// The key for the signature of the content with the program, if that has to be checked.
    #[doc(alias = "check_verification_data")]
    content_modulus: Option<Modulus>,
}

impl fmt::Debug for Meta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Meta")
            .field("npdm", &self.npdm)
            .field("acid", &self.acid)
            .field("aci", &self.aci)
            .finish_non_exhaustive()
    }
}

/// Returns where a part is in the file.
#[doc(alias = "ValidateSubregion")]
fn part(base: &Range<usize>, header_size: usize, offset: u32, size: u32) -> Result<Range<usize>> {
    let (start, size) = (offset as usize, size as usize);
    if start < header_size || start > base.len() || size > base.len() - start {
        return Err(ldr::INVALID_META);
    }
    Ok(base.start + start..base.start + start + size)
}

fn header<T: Pod>(data: &[u8], part: &Range<usize>) -> Result<T> {
    let header = data[part.clone()].get(..size_of::<T>());
    header
        .map(bytemuck::pod_read_unaligned)
        .ok_or(ldr::INVALID_META)
}

impl Meta {
    #[doc(alias = "LoadMetaFromFile")]
    pub fn read(file: &dyn File, is_development: bool) -> Result<Self> {
        let size = usize::try_from(file.size()?).unwrap_or_default();
        if size > SIZE_MAX {
            return Err(ldr::META_OVERFLOW);
        }
        let mut data = try_buffer(size, fs::ALLOCATION_MEMORY_FAILED_NEW)?;
        file.read_exact(0, &mut data)?;
        Self::parse(data, is_development)
    }

    fn parse(data: Vec<u8>, is_development: bool) -> Result<Self> {
        let whole = 0..data.len();
        let npdm: Npdm = header(&data, &whole)?;
        if npdm.magic != Npdm::MAGIC {
            return Err(ldr::INVALID_META);
        }
        let npdm_size = size_of::<Npdm>();
        let acid_part = part(&whole, npdm_size, npdm.acid_offset, npdm.acid_size)?;
        let acid: Acid = header(&data, &acid_part)?;
        let aci_part = part(&whole, npdm_size, npdm.aci_offset, npdm.aci_size)?;
        let aci: Aci = header(&data, &aci_part)?;

        if acid.magic != Acid::MAGIC
            || !is_development && !acid.flags.contains(AcidFlags::PRODUCTION)
        {
            return Err(ldr::INVALID_META);
        }
        // Newer versions could mean something else than older ones.
        if u32::from(acid.unknown_209) < KernelVersion::SUPPORTED.sdk_major()
            && (acid.version != 0 || acid.unknown_209 != 0)
        {
            return Err(ldr::INVALID_META);
        }
        for (offset, size) in [
            (acid.fac_offset, acid.fac_size),
            (acid.sac_offset, acid.sac_size),
            (acid.kac_offset, acid.kac_size),
        ] {
            part(&acid_part, size_of::<Acid>(), offset, size)?;
        }
        if aci.magic != Aci::MAGIC {
            return Err(ldr::INVALID_META);
        }
        for (offset, size) in [
            (aci.fah_offset, aci.fah_size),
            (aci.sac_offset, aci.sac_size),
            (aci.kac_offset, aci.kac_size),
        ] {
            part(&aci_part, size_of::<Aci>(), offset, size)?;
        }
        Ok(Self {
            data,
            npdm,
            acid,
            aci,
            content_modulus: None,
        })
    }

    fn acid_part(&self, offset: u32, size: u32) -> Range<usize> {
        let start = self.npdm.acid_offset as usize + offset as usize;
        start..start + size as usize
    }

    fn aci_part(&self, offset: u32, size: u32) -> Range<usize> {
        let start = self.npdm.aci_offset as usize + offset as usize;
        start..start + size as usize
    }

    /// Returns the kernel capabilities that the program may have, and those that it asks for.
    #[doc(alias("acid_kac", "aci_kac"))]
    fn capability_parts(&self) -> [Range<usize>; 2] {
        [
            self.acid_part(self.acid.kac_offset, self.acid.kac_size),
            self.aci_part(self.aci.kac_offset, self.aci.kac_size),
        ]
    }

    /// Returns the kernel capabilities that the program asks for.
    pub fn capabilities(&self) -> &[u8] {
        let [_, requested] = self.capability_parts();
        &self.data[requested]
    }

    pub fn program_info_flags(&self) -> ProgramInfoFlags {
        capabilities::program_info_flags(self.capabilities())
    }

    #[doc(alias = "IsApplication")]
    pub fn is_application(&self) -> bool {
        self.program_info_flags().application_type() == ProgramInfoFlags::APPLICATION
    }

    #[doc(alias = "IsApplet")]
    pub fn is_applet(&self) -> bool {
        self.program_info_flags().application_type() == ProgramInfoFlags::APPLET
    }

    #[doc(alias = "GetProcessAddressSpace")]
    pub const fn address_space(&self) -> ProcessAddressSpace {
        self.npdm.flags0.process_address_space()
    }

    /// Returns what the process manager has to know.
    #[doc(alias = "GetProgramInfoFromMeta")]
    pub fn program_info(&self) -> Result<ProgramInfo> {
        let mut info = ProgramInfo::zeroed();
        info.main_thread_priority = self.npdm.main_thread_priority;
        info.default_cpu_id = self.npdm.default_cpu_id;
        info.main_thread_stack_size = self.npdm.main_thread_stack_size;
        info.program_id = self.aci.program_id;

        let (acid, aci) = (&self.acid, &self.aci);
        let mut rest = info.access_control.as_mut_slice();
        for (part, size) in [
            (
                self.acid_part(acid.sac_offset, acid.sac_size),
                &mut info.acid_sac_size,
            ),
            (
                self.aci_part(aci.sac_offset, aci.sac_size),
                &mut info.aci_sac_size,
            ),
            (
                self.acid_part(acid.fac_offset, acid.fac_size),
                &mut info.acid_fac_size,
            ),
            (
                self.aci_part(aci.fah_offset, aci.fah_size),
                &mut info.aci_fah_size,
            ),
        ] {
            let output = rest.split_off_mut(..part.len());
            output
                .ok_or(ldr::INTERNAL_ERROR)?
                .copy_from_slice(&self.data[part.clone()]);
            *size = part.len() as u32;
        }
        info.flags = self.program_info_flags();
        Ok(info)
    }

    /// Checks the signature of the access control data. If it is good, returns the key for the
    /// signature of the content with the program.
    #[doc(alias = "ValidateAcidSignature")]
    fn check_signature(&self, policy: &Policy<'_>) -> Result<Option<Modulus>> {
        if target_firmware() < TargetFirmware::V10_0_0 {
            return Ok(None);
        }
        let moduli = match policy.is_development {
            true => &policy.moduli.development,
            false => &policy.moduli.retail,
        };
        let modulus = moduli.get(self.npdm.signature_key_generation as usize);
        let modulus = modulus.ok_or(ldr::INVALID_META)?;
        let signed = self.npdm.acid_offset as usize + size_of_val(&self.acid.signature)..;
        let signed = self.data[signed].get(..self.acid.size as usize);
        let is_valid = modulus.as_ref().zip(signed).is_some_and(|(modulus, data)| {
            is_signature_valid(modulus, &self.acid.signature, &Sha256::digest(data))
        });
        if !is_valid && policy.is_verification_enabled {
            return Err(ldr::INVALID_ACID_SIGNATURE);
        }
        Ok(is_valid.then_some(self.acid.modulus))
    }

    /// Makes the homebrew loader look like the program that it replaces.
    fn replace(&mut self, original: Option<&Self>, status: OverrideStatus) {
        let capability_parts = self.capability_parts();
        if let Some(original) = original {
            if target_firmware() >= TargetFirmware::V5_0_0 {
                self.acid.flags -= AcidFlags::POOL_PARTITION_MASK;
                self.acid.flags |= original.acid.flags & AcidFlags::POOL_PARTITION_MASK;
            }
            let flags = original.program_info_flags();
            for part in capability_parts.clone() {
                capabilities::set_program_info_flags(&mut self.data[part], flags);
            }
        }

        if status.has_override_address_space() {
            let address_space = match status.address_space() {
                OverrideFlags::ADDRESS_SPACE_64_BIT_36 => ProcessAddressSpace::BIT_64_36,
                OverrideFlags::ADDRESS_SPACE_32_BIT_NO_RESERVED => {
                    ProcessAddressSpace::BIT_32_NO_RESERVED
                }
                _ => ProcessAddressSpace::BIT_64_39,
            };
            self.npdm.flags0 -= NpdmFlags0::PROCESS_ADDRESS_SPACE_MASK;
            self.npdm.flags0 |= NpdmFlags0::from_bits_retain(
                address_space.0 << NpdmFlags0::PROCESS_ADDRESS_SPACE_SHIFT,
            );
        }

        const APPLICATION_PRIORITY: u8 = 44;
        const APPLET_PRIORITY: u8 = 40;
        if self.is_applet() && self.npdm.main_thread_priority == APPLICATION_PRIORITY {
            self.npdm.main_thread_priority = APPLET_PRIORITY;
        }

        for part in capability_parts {
            capabilities::force_debug(&mut self.data[part]);
        }
    }

    /// Checks that the program may do what it asks for, and that its files come from its owner.
    ///
    /// There is no check for the oldest version that may start.
    #[doc(alias = "ValidateMeta")]
    pub fn check(&self, policy: &Policy<'_>, verification_data: &CodeVerificationData) -> Result {
        let program_ids = self.acid.program_id_min..=self.acid.program_id_max;
        if !program_ids.contains(&self.aci.program_id) {
            return Err(ldr::INVALID_PROGRAM_ID);
        }
        let [allowed, requested] = self.capability_parts();
        capabilities::check(&self.data[allowed], &self.data[requested])?;

        let Some(modulus) = &self.content_modulus else {
            return Ok(());
        };
        let hash = &verification_data.target_hash;
        if is_signature_valid(modulus, &verification_data.signature, hash) {
            return Ok(());
        }
        // Consoles for developers also start a few programs whose content has no signature.
        if !policy.is_development
            || verification_data.has_data()
            || !self.is_approved_without_signature()
        {
            return Err(ldr::INVALID_NCA_SIGNATURE);
        }
        Ok(())
    }

    #[doc(alias = "IsUnqualifiedApproval")]
    fn is_approved_without_signature(&self) -> bool {
        self.acid.flags.contains(AcidFlags::UNQUALIFIED_APPROVAL)
            || self.is_application()
                && self.acid.program_id_min == self.acid.program_id_max
                && UNQUALIFIED_APPROVAL_PROGRAM_IDS
                    .binary_search(&self.acid.program_id_min)
                    .is_ok()
    }
}

#[doc(alias = "VerifyRsa2048PssSha256WithHash")]
fn is_signature_valid(modulus: &Modulus, signature: &[u8; 0x100], hash: &[u8; 0x20]) -> bool {
    RsaKey::<64>::new(modulus, &EXPONENT)
        .is_ok_and(|key| pss::verify::<Sha256, _>(&key, signature, hash))
}

/// Games that were made before their access control data had a flag for this.
#[doc(alias = "UnqualifiedApprovalProgramIds")]
const UNQUALIFIED_APPROVAL_PROGRAM_IDS: [ProgramId; 20] = [
    ProgramId(0x0100_03F0_03A3_4000), // Pokemon: Let's Go, Pikachu!
    ProgramId(0x0100_1520_0002_2000), // Mario Kart 8 Deluxe
    ProgramId(0x0100_1650_0350_4000), // Nintendo Labo Toy-Con 04: VR Kit
    ProgramId(0x0100_1870_03A3_6000), // Pokemon: Let's Go, Eevee!
    ProgramId(0x0100_2E50_08C5_6000), // Pokemon Sword [Live Tournament]
    ProgramId(0x0100_2FF0_08C2_4000), // Ring Fit Adventure
    ProgramId(0x0100_4990_0F54_6001), // Super Mario 3D All-Stars: Super Mario 64
    ProgramId(0x0100_57D0_0ECE_4000), // Nintendo Switch Online (Nintendo 64) [Japan]
    ProgramId(0x0100_6F80_0232_6000), // Animal Crossing: New Horizons
    ProgramId(0x0100_6FB0_0F50_E000), // Pokemon: Let's Go, Eevee! [China]
    ProgramId(0x0100_7030_0F50_C000), // Pokemon: Let's Go, Pikachu! [China]
    ProgramId(0x0100_7510_0E8E_C000), // Mario Kart 8 Deluxe [China]
    ProgramId(0x0100_8DB0_08C2_C000), // Pokemon Shield
    ProgramId(0x0100_9AD0_08C4_C000), // Pokemon: Let's Go, Pikachu! [Kiosk]
    ProgramId(0x0100_A660_0338_4000), // Hulu
    ProgramId(0x0100_ABF0_0896_8000), // Pokemon Sword
    ProgramId(0x0100_C9A0_0ECE_6000), // Nintendo Switch Online (Nintendo 64) [America]
    ProgramId(0x0100_ED10_0BA3_A000), // Mario Kart Live: Home Circuit
    ProgramId(0x0100_F380_11CF_E000), // Animal Crossing: New Horizons Island Transfer Tool
    ProgramId(0x0100_F6B0_1102_8000), // Ring Fit Adventure [China]
];

/// Keeps the last file, because the process manager needs each one twice.
#[doc(alias = "MetaLoader")]
#[derive(Debug, Default)]
pub struct MetaCache(Option<(ProgramId, OverrideStatus, Meta)>);

impl MetaCache {
    pub const fn new() -> Self {
        Self(None)
    }

    #[doc(alias = "LoadMetaFromCache")]
    pub fn get_or_load(
        &mut self,
        policy: &Policy<'_>,
        location: &ProgramLocation,
        status: OverrideStatus,
        code: &Code,
    ) -> Result<&Meta> {
        let is_cached = matches!(&self.0, Some((id, cached_status, _))
            if *id == location.program_id && *cached_status == status);
        match is_cached {
            true => Ok(&self.0.as_ref().expect("it is there").2),
            false => self.load(policy, location, status, code),
        }
    }

    #[doc(alias = "LoadMeta")]
    pub fn load(
        &mut self,
        policy: &Policy<'_>,
        location: &ProgramLocation,
        status: OverrideStatus,
        code: &Code,
    ) -> Result<&Meta> {
        self.0 = None;
        let program_id = location.program_id;
        let read = |file: Box<dyn File>| Meta::read(&*file, policy.is_development);
        let mut meta = read(code.open_file(FILE_NAME)?)?;
        meta.acid.program_id_min = program_id;
        meta.acid.program_id_max = program_id;
        meta.aci.program_id = program_id;

        if status.is_hbl() {
            let original = code.open_replaced_file(FILE_NAME).and_then(read);
            meta.replace(original.as_ref().ok(), status);
        } else if target_firmware() >= TargetFirmware::V10_0_0
            // Without a storage there are no original files.
            && (location.storage_id != StorageId::NONE || program_id.is_application())
        {
            let original = read(code.open_original_file(FILE_NAME)?)?;
            meta.content_modulus = original.check_signature(policy)?;
        }
        Ok(&self.0.insert((program_id, status, meta)).2)
    }
}

const FILE_NAME: &str = "main.npdm";
