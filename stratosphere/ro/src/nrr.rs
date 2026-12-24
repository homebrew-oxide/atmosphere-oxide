// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Lists of the modules that a program may load.

use core::hint::black_box;
use core::ops::{Deref, Range};

use ams_crypto::{Digest, RsaKey, pss};
use ams_ncm_types::ProgramId;
use ams_os::memory::ProcessMemoryRegion;
use ams_os::target_firmware;
use ams_results::{Result, ro};
use ams_ro::{NrrHeader, NrrKind};
use ams_sf::TargetFirmware;

use crate::{Sha256, System};

type Hash = [u8; 0x20];

const EXPONENT: [u8; 3] = [1, 0, 1];

/// The largest table of hashes starts right after the header.
const PREFIX_SIZE: usize = size_of::<NrrHeader>() - NrrHeader::SIGNED_AREA_OFFSET;

/// The moduli of the keys that certify the keys for lists, one for each key generation.
///
/// They are not part of the source code. Without them, only consoles with the setting
/// `ro!ease_nro_restriction` can load modules.
#[derive(Clone, Copy, Debug)]
pub struct CertificationModuli {
    #[doc(alias = "ProdModuli")]
    pub retail: [Option<[u8; 0x100]>; 2],
    #[doc(alias = "DevModuli")]
    pub development: [Option<[u8; 0x100]>; 2],
}

/// Who wants to use a list.
#[derive(Clone, Copy, Debug)]
pub struct User {
    pub program_id: ProgramId,
    /// Nothing if it does not matter.
    pub kind: Option<NrrKind>,
}

fn verify(modulus: &[u8], signature: &[u8], hash: &Hash) -> Result {
    RsaKey::<64>::new(modulus, &EXPONENT)
        .is_ok_and(|key| pss::verify::<Sha256, _>(&key, signature, hash))
        .then_some(())
        .ok_or(ro::NOT_AUTHORIZED)
}

/// Checks a list and returns the hash of everything that its signature covers.
#[doc(alias = "ValidateNrr")]
fn check(
    system: &impl System,
    moduli: &CertificationModuli,
    header: &NrrHeader,
    list: &[u8],
    user: User,
) -> Result<Hash> {
    if header.magic != NrrHeader::MAGIC {
        return Err(ro::INVALID_NRR);
    }
    if header.size as usize != list.len() {
        return Err(ro::INVALID_SIZE);
    }
    let last_generation = match target_firmware() >= TargetFirmware::V9_1_0 {
        true => 1,
        false => 0,
    };
    if header.key_generation > last_generation {
        return Err(ro::NOT_AUTHORIZED);
    }

    let hash = Sha256::digest(&list[NrrHeader::SIGNED_AREA_OFFSET..]);
    if system.is_restriction_eased() {
        return Ok(hash);
    }
    let moduli = match system.is_development() {
        true => &moduli.development,
        false => &moduli.retail,
    };
    let modulus = moduli[header.key_generation as usize].as_ref();
    let certification = &header.certification;
    let signed_area = Sha256::digest(certification.signed_area());
    verify(
        modulus.ok_or(ro::NOT_AUTHORIZED)?,
        &certification.signature,
        &signed_area,
    )?;
    if !header.is_program_id_valid() {
        return Err(ro::NOT_AUTHORIZED);
    }
    verify(&certification.public_key, &header.signature, &hash)?;
    if header.program_id != user.program_id {
        return Err(ro::INVALID_NRR);
    }
    if target_firmware() >= TargetFirmware::V7_0_0
        && user.kind.is_some_and(|kind| header.kind != kind)
    {
        return Err(ro::INVALID_NRR_KIND);
    }
    Ok(hash)
}

/// A list that a program registered.
#[doc(alias = "NrrInfo")]
pub struct Nrr<M> {
    list: M,
    /// Where the hashes are in the list. Nothing if they are not inside of it.
    hashes: Option<Range<usize>>,
    /// What the signature covers before the hashes.
    prefix: [u8; PREFIX_SIZE],
    signed_area_hash: Hash,
    pub heap: ProcessMemoryRegion,
    pub code_address: u64,
}

impl<M: Deref<Target = [u8]>> Nrr<M> {
    /// Checks a list, which is mapped as code of the process.
    #[doc(alias = "MapAndValidateNrr")]
    pub fn new(
        system: &impl System,
        moduli: &CertificationModuli,
        list: M,
        user: User,
        heap: ProcessMemoryRegion,
        code_address: u64,
    ) -> Result<Self> {
        let header: NrrHeader = bytemuck::pod_read_unaligned(&list[..size_of::<NrrHeader>()]);
        let signed_area_hash = check(system, moduli, &header, &list, user)?;

        let start = header.hashes_offset as usize;
        let size = header.hash_count as usize * size_of::<Hash>();
        let is_inside = (NrrHeader::SIGNED_AREA_OFFSET..=size_of::<NrrHeader>()).contains(&start)
            && start + size <= list.len();
        let prefix = &list[NrrHeader::SIGNED_AREA_OFFSET..size_of::<NrrHeader>()];
        Ok(Self {
            hashes: is_inside.then(|| start..start + size),
            prefix: prefix.try_into().expect("the size is the same"),
            list,
            signed_area_hash,
            heap,
            code_address,
        })
    }

    /// Returns whether the list allows the module with this hash.
    #[doc(alias = "ValidateHasNroHash")]
    pub fn contains(&self, hash: &Hash) -> bool {
        let Some(range) = self.hashes.clone().filter(|range| !range.is_empty()) else {
            return false;
        };
        let hashes: &[Hash] = self.list[range.clone()].as_chunks().0;
        hashes.binary_search(hash).is_ok() && self.is_entry_valid(range, hashes, hash)
    }

    /// Finds the hash again, and checks at the same time that the list has not changed since its
    /// signature was checked.
    #[doc(alias = "ValidateNrrHashTableEntry")]
    fn is_entry_valid(&self, range: Range<usize>, hashes: &[Hash], hash: &Hash) -> bool {
        let mut signed_area = Sha256::new();
        signed_area.update(&self.prefix[..range.start - NrrHeader::SIGNED_AREA_OFFSET]);
        let mut is_found = false;
        for entry in hashes {
            // Hardware could still change the memory, so both uses get the same copy.
            let entry = black_box(*entry);
            signed_area.update(&entry);
            is_found |= entry == *hash;
        }
        // Only zeros come after the hashes.
        let mut rest = self.list.len() - range.end;
        while rest > 0 {
            let zeros = &[0; 0x40][..rest.min(0x40)];
            signed_area.update(zeros);
            rest -= zeros.len();
        }
        is_found & (signed_area.finish() == self.signed_area_hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::console::{Console, MODULI, PROGRAM, list};

    #[test]
    fn changes_after_the_check_are_found() {
        let hashes = [[1; 0x20], [2; 0x20], [3; 0x20]];
        let console = Console::new();
        let user = User {
            program_id: ProgramId(PROGRAM),
            kind: None,
        };
        let heap = ProcessMemoryRegion::default();
        let mut list = Nrr::new(&console, &MODULI, list(&hashes), user, heap, 0).unwrap();
        for hash in &hashes {
            assert!(list.contains(hash));
        }
        assert!(!list.contains(&[4; 0x20]));
        let last = size_of::<NrrHeader>() + 2 * size_of::<Hash>();
        list.list[last..][..0x20].fill(4);
        for byte in 0..5 {
            assert!(!list.contains(&[byte; 0x20]));
        }
    }
}
