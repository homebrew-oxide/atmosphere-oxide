// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Random numbers that are not for cryptography.

use ams_svc::{Handle, InfoType};
use ams_svc_user::info;
use ams_util::TinyMt;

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

/// Returns a random number from zero to `max`.
#[cfg_attr(not(target_os = "horizon"), allow(dead_code))]
#[doc(alias = "AddressSpaceAllocatorDefaultGenerateRandom")]
pub(crate) fn random_for_address(max: u64) -> u64 {
    ADDRESSES.with(TinyMt::next_u64) % (max + 1)
}
