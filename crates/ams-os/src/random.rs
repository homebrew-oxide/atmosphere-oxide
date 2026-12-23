// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Random numbers that are not for cryptography.

use ams_svc::{Handle, InfoType};
use ams_svc_user::info;
use ams_util::{TinyMt, Uuid};

use crate::expect_success;
use crate::sync::Mutex;

/// A generator that takes its seed from the kernel when it is first used.
struct Generator {
    state: Mutex<Option<TinyMt>>,
    /// The first of two entropy values of the process that make the seed.
    entropy: u64,
}

/// For everybody.
static PUBLIC: Generator = Generator::new(0);
/// For addresses. Nobody else sees numbers of this generator.
#[doc(alias = "RngManager")]
static ADDRESSES: Generator = Generator::new(2);

impl Generator {
    const fn new(entropy: u64) -> Self {
        Self {
            state: Mutex::new(None),
            entropy,
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut TinyMt) -> R) -> R {
        let mut state = self.state.lock();
        f(state.get_or_insert_with(|| TinyMt::from_seeds(&self.seed())))
    }

    #[doc(alias = "InitializeRandomImpl")]
    fn seed(&self) -> [u32; 4] {
        let entropy =
            |index| expect_success(info(InfoType::RANDOM_ENTROPY, Handle::INVALID, index));
        let (low, high) = (entropy(self.entropy), entropy(self.entropy + 1));
        [
            low as u32,
            (low >> 32) as u32,
            high as u32,
            (high >> 32) as u32,
        ]
    }
}

/// Fills a buffer with random bytes. Use the crypto crates for keys and nonces.
#[doc(alias = "GenerateRandomBytes")]
pub fn fill_random(buffer: &mut [u8]) {
    PUBLIC.with(|generator| generator.fill(buffer));
}

/// Returns a random number.
pub fn random_u64() -> u64 {
    PUBLIC.with(TinyMt::next_u64)
}

/// Returns a random number below `end`.
///
/// # Panics
///
/// Panics if `end` is zero.
#[doc(alias = "GenerateRandomU32")]
#[doc(alias = "GenerateRandomU64")]
pub fn random_below(end: u64) -> u64 {
    // The numbers from here on would make some results more likely than others.
    let limit = u64::MAX / end * end;
    loop {
        let number = random_u64();
        if number < limit {
            return number % end;
        }
    }
}

/// Returns a new identifier. All bits are random except for the version and the variant.
#[doc(alias = "GenerateUuid")]
pub fn random_uuid() -> Uuid {
    let mut bytes = [0; 16];
    fill_random(&mut bytes);
    bytes[6] = bytes[6] & 0x0F | 0x40;
    // The standard has 0x80 here. Upstream's value is not the same, and other programs may see it.
    bytes[8] = bytes[8] & 0x3F | 0x40;
    Uuid(bytes)
}

/// Returns a random number from zero to `max`.
#[doc(alias = "AddressSpaceAllocatorDefaultGenerateRandom")]
pub(crate) fn random_for_address(max: u64) -> u64 {
    ADDRESSES.with(TinyMt::next_u64) % (max + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_have_a_version_and_differ() {
        ams_svc_user::simulation::run(|| {
            let ids = [(); 100].map(|()| random_uuid());
            for (index, id) in ids.iter().enumerate() {
                assert_eq!((id.0[6] >> 4, id.0[8] >> 6), (4, 1));
                assert!(!ids[..index].contains(id));
            }
        });
    }
}
