// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The hashes that protect the content of an archive.

use ams_crypto::{Digest, Sha3_256};

#[cfg(not(target_os = "horizon"))]
pub(crate) use ams_crypto::Sha256;
#[cfg(target_os = "horizon")]
pub(crate) use ams_crypto_arm64::Sha256;

#[doc(alias = "IHash256Generator::HashSize")]
pub const HASH_SIZE: usize = 32;

/// A hash with 256 bits.
pub type Hash = [u8; HASH_SIZE];

/// The function that calculates the hashes.
///
/// Upstream has a generator, a factory and a selector for it, all with virtual functions.
#[doc(alias("HashAlgorithmType", "ShaHashGeneratorFactorySelector"))]
#[doc(alias("IHash256GeneratorFactory", "IHash256GeneratorFactorySelector"))]
#[doc(alias("Sha256HashGeneratorFactory", "Sha3256HashGeneratorFactory"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HashAlgorithm {
    Sha2 = 0,
    Sha3 = 1,
}

impl HashAlgorithm {
    /// Returns the hash of `data`.
    #[doc(alias = "GenerateHash")]
    pub fn hash(self, data: &[u8]) -> Hash {
        self.hash_parts(&[data])
    }

    /// Returns the hash of all parts, one after the other.
    #[doc(alias("IHash256Generator", "ShaHashGenerator"))]
    pub fn hash_parts(self, parts: &[&[u8]]) -> Hash {
        match self {
            Self::Sha2 => hash_parts::<Sha256>(parts),
            Self::Sha3 => hash_parts::<Sha3_256>(parts),
        }
    }
}

fn hash_parts<D: Digest>(parts: &[&[u8]]) -> D::Output {
    let mut hash = D::new();
    parts.iter().for_each(|part| hash.update(part));
    hash.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn algorithms() {
        let sha2 = HashAlgorithm::Sha2.hash(b"abc");
        assert_eq!(sha2[..4], [0xBA, 0x78, 0x16, 0xBF]);
        assert_eq!(sha2, HashAlgorithm::Sha2.hash_parts(&[b"a", b"bc"]));
        let sha3 = HashAlgorithm::Sha3.hash(b"abc");
        assert_eq!(sha3[..4], [0x3A, 0x98, 0x5D, 0xA7]);
    }
}
