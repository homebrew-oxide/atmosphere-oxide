// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Makes the files of programs.

use std::sync::LazyLock;

use ams_crypto::{Digest, RsaKey, mgf1_xor};
use ams_fs::CodeVerificationData;
use ams_ldr::{
    Aci, Acid, AcidFlags, Npdm, NpdmFlags0, NsoFlags, NsoHeader, ProcessAddressSpace, SegmentInfo,
};
use ams_ncm_types::ProgramId;
use bytemuck::Zeroable;

use super::keys::{AUTHORITY, KeyPair, PUBLISHER};
use crate::{AcidModuli, Sha256};

pub const MODULI: AcidModuli = AcidModuli {
    retail: [Some(AUTHORITY.modulus), None],
    development: [None, Some(AUTHORITY.modulus)],
};

/// Creates a capability from its kind and its other bits.
pub const fn capability(kind: u32, value: u32) -> u32 {
    ((1 << kind) - 1) | (value << (kind + 1))
}

/// The capabilities that all programs have here: priorities, cores and one group of calls.
pub const CAPABILITIES: [u32; 2] = [
    capability(3, 59 | 28 << 6 | 3 << 20),
    capability(4, 0xFF_FFFE),
];

pub const APPLICATION: u32 = capability(13, 1);
pub const APPLET: u32 = capability(13, 2);

/// The parts of a `main.npdm`.
#[derive(Clone)]
pub struct NpdmFile {
    pub npdm: Npdm,
    pub acid: Acid,
    pub aci: Aci,
    /// The capabilities that are allowed, and those that the program asks for.
    pub capabilities: [Vec<u32>; 2],
    pub acid_fac: Vec<u8>,
    pub acid_sac: Vec<u8>,
    pub aci_fah: Vec<u8>,
    pub aci_sac: Vec<u8>,
}

impl NpdmFile {
    /// Describes a system module.
    pub fn new(program_id: ProgramId) -> Self {
        let mut npdm = Npdm::zeroed();
        npdm.magic = Npdm::MAGIC;
        npdm.flags0 = NpdmFlags0::IS_64_BIT_INSTRUCTION;
        npdm.main_thread_priority = 44;
        npdm.default_cpu_id = 3;
        npdm.main_thread_stack_size = 0x4000;
        npdm.version = 5;
        npdm.program_name = *b"A longer name\0\0\0";
        let mut acid = Acid::zeroed();
        acid.magic = Acid::MAGIC;
        acid.modulus = PUBLISHER.modulus;
        acid.flags = AcidFlags::PRODUCTION | AcidFlags::from_bits_retain(2 << 2);
        acid.program_id_min = program_id;
        acid.program_id_max = program_id;
        let mut aci = Aci::zeroed();
        aci.magic = Aci::MAGIC;
        aci.program_id = program_id;
        let mut file = Self {
            npdm,
            acid,
            aci,
            capabilities: [CAPABILITIES.to_vec(), CAPABILITIES.to_vec()],
            acid_fac: vec![1, 0, 0],
            acid_sac: b"\x01a*".to_vec(),
            aci_fah: vec![1, 0, 0, 0, 0],
            aci_sac: b"\x01ab".to_vec(),
        };
        file.set_address_space(ProcessAddressSpace::BIT_64_39);
        file
    }

    pub fn set_address_space(&mut self, address_space: ProcessAddressSpace) {
        let bits = address_space.0 << NpdmFlags0::PROCESS_ADDRESS_SPACE_SHIFT;
        self.npdm.flags0 -= NpdmFlags0::PROCESS_ADDRESS_SPACE_MASK;
        self.npdm.flags0 |= NpdmFlags0::from_bits_retain(bits);
    }

    /// Allows a capability and asks for it.
    pub fn add_capability(&mut self, capability: u32) {
        for capabilities in &mut self.capabilities {
            capabilities.push(capability);
        }
    }

    /// Makes the file. `change` gets the headers after their offsets and sizes are set.
    pub fn build_with(
        &self,
        change: impl FnOnce(&mut Npdm, &mut Acid, &mut Aci),
        sign: impl FnOnce(&mut Acid, &[u8]),
    ) -> Vec<u8> {
        let mut parts = self.clone();
        let [allowed, requested] = self.capabilities.clone().map(|words| {
            words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
        });

        let mut acid = vec![0; size_of::<Acid>()];
        let append = |file: &mut Vec<u8>, part: &[u8]| {
            // Parts do not have to be aligned.
            let place = (file.len() as u32, part.len() as u32);
            file.extend(part);
            place
        };
        let header = &mut parts.acid;
        (header.fac_offset, header.fac_size) = append(&mut acid, &self.acid_fac);
        (header.sac_offset, header.sac_size) = append(&mut acid, &self.acid_sac);
        (header.kac_offset, header.kac_size) = append(&mut acid, &allowed);
        header.size = (acid.len() - header.signature.len()) as u32;
        let mut aci = vec![0; size_of::<Aci>()];
        let header = &mut parts.aci;
        (header.fah_offset, header.fah_size) = append(&mut aci, &self.aci_fah);
        (header.sac_offset, header.sac_size) = append(&mut aci, &self.aci_sac);
        (header.kac_offset, header.kac_size) = append(&mut aci, &requested);

        let header = &mut parts.npdm;
        header.acid_offset = size_of::<Npdm>() as u32;
        header.acid_size = acid.len() as u32;
        header.aci_offset = header.acid_offset + header.acid_size;
        header.aci_size = aci.len() as u32;
        change(&mut parts.npdm, &mut parts.acid, &mut parts.aci);

        let (start, _) = acid.split_at_mut(size_of::<Acid>());
        start.copy_from_slice(bytemuck::bytes_of(&parts.acid));
        sign(&mut parts.acid, &acid[0x100..]);
        acid[..0x100].copy_from_slice(&parts.acid.signature);
        aci[..size_of::<Aci>()].copy_from_slice(bytemuck::bytes_of(&parts.aci));
        [bytemuck::bytes_of(&parts.npdm), &acid, &aci].concat()
    }

    /// Makes the file without a signature.
    pub fn build(&self) -> Vec<u8> {
        self.build_with(|_, _, _| {}, |_, _| {})
    }

    /// Makes the file with a signature, which takes a while.
    pub fn build_signed(&self) -> Vec<u8> {
        let sign = |acid: &mut Acid, data: &[u8]| {
            acid.signature = sign(&AUTHORITY, &Sha256::digest(data));
        };
        self.build_with(|_, _, _| {}, sign)
    }
}

/// Makes an RSA-PSS signature of a SHA-256 hash.
fn sign(key: &KeyPair, hash: &[u8; 0x20]) -> [u8; 0x100] {
    const SALT: [u8; 0x20] = [0x5A; 0x20];
    let hash = Sha256::digest(&[&[0; 8][..], hash, &SALT].concat());
    let mut data = vec![0; 0x100 - 0x20 - 1];
    let salt_start = data.len() - SALT.len();
    data[salt_start - 1] = 1;
    data[salt_start..].copy_from_slice(&SALT);
    mgf1_xor::<Sha256>(&mut data, &hash);
    data[0] &= 0x7F;
    data.extend(hash);
    data.push(0xBC);
    let key = RsaKey::<64>::new(&key.modulus, &key.private_exponent).unwrap();
    key.apply(&mut data);
    data.try_into().unwrap()
}

/// Proves that a content comes from the owner of the key in [`Acid::modulus`].
pub static VERIFICATION_DATA: LazyLock<CodeVerificationData> = LazyLock::new(|| {
    let mut data = CodeVerificationData::default();
    data.target_hash = [0x77; 0x20];
    data.signature = sign(&PUBLISHER, &data.target_hash);
    data.set_has_data(true);
    data
});

pub const APPLICATION_ID: ProgramId = ProgramId(0x0100_1234_5678_A000);

/// A signed description of [`APPLICATION_ID`].
pub static APPLICATION_NPDM: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let mut file = NpdmFile::new(APPLICATION_ID);
    file.add_capability(APPLICATION);
    file.acid.flags = AcidFlags::PRODUCTION;
    file.build_signed()
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    None,
    Lz4,
    Zbic,
}

/// Returns a byte of a segment that [`NsoFile`] makes. Each quarter of a page is another one.
pub fn byte(id: u8, segment: usize, offset: usize) -> u8 {
    let part = offset / 0x400 % 11 * 3 + segment;
    id.wrapping_mul(0x25).wrapping_add(part as u8)
}

/// A module in the form of a file.
#[derive(Clone)]
pub struct NsoFile {
    pub header: NsoHeader,
    pub data: Vec<u8>,
}

impl NsoFile {
    /// Makes a module whose segments start on the next pages. `id` is the start of its ID.
    pub fn new(id: u8, sizes: [usize; 3], bss_size: u32, compression: Compression) -> Self {
        let mut header = NsoHeader::zeroed();
        header.magic = NsoHeader::MAGIC;
        header.module_id[0] = id;
        header.flags = match compression {
            Compression::None => NsoFlags::empty(),
            Compression::Lz4 => NsoFlags::from_bits_retain(7),
            Compression::Zbic => NsoFlags::from_bits_retain(7) | NsoFlags::USE_ZBIC_COMPRESSION,
        };
        header.flags |= NsoFlags::CHECK_HASH_TEXT
            | NsoFlags::CHECK_HASH_READ_ONLY
            | NsoFlags::CHECK_HASH_READ_WRITE;
        let mut data = Vec::new();
        let mut address = 0;
        for (index, size) in sizes.into_iter().enumerate() {
            let segment: Vec<u8> = (0..size).map(|offset| byte(id, index, offset)).collect();
            let file_offset = (size_of::<NsoHeader>() + data.len()) as u32;
            header.segments[index] = SegmentInfo::new(file_offset, address, size as u32);
            header.segment_hashes[index] = Sha256::digest(&segment);
            address = (address + size as u32).next_multiple_of(0x1000);
            let compressed = match compression {
                Compression::None => segment,
                Compression::Lz4 => lz4_flex::block::compress(&segment),
                Compression::Zbic => compress_zbic(&segment),
            };
            header.compressed_sizes[index] = compressed.len() as u32;
            data.extend(compressed);
        }
        header.set_bss_size(bss_size);
        Self { header, data }
    }

    pub fn build(&self) -> Vec<u8> {
        [bytemuck::bytes_of(&self.header), &self.data].concat()
    }
}

/// Makes a frame with one block for each run of the same byte.
fn compress_zbic(data: &[u8]) -> Vec<u8> {
    const RUN: u32 = 1 << 1;
    // The frame has one segment and tells the size of the data in four bytes.
    let mut frame = [0x5A, 0x42, 0x49, 0x43, 0xA0].to_vec();
    frame.extend((data.len() as u32).to_le_bytes());
    let mut runs = data.chunk_by(|a, b| a == b).peekable();
    while let Some(run) = runs.next() {
        let is_last = u32::from(runs.peek().is_none());
        let header = (run.len() as u32) << 3 | RUN | is_last;
        frame.extend(&header.to_le_bytes()[..3]);
        frame.push(run[0]);
    }
    frame
}
