// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Random numbers, mostly for addresses that nobody can guess.

use core::fmt;

use ams_crypto::{Aes128, CtrDrbg, DrbgError};
use ams_kern_base::mutex::InterruptMutex;
use ams_util::TinyMt;

type Generator = CtrDrbg<Aes128>;

const OUTPUT_SIZE: usize = 8 * 16;
const WORD_SIZE: usize = size_of::<u32>();

/// The random number generator of the kernel.
///
/// Until [`Random::initialize`] every number comes directly from the source of
/// entropy, which is slow.
pub struct Random {
    entropy: fn(&mut [u8]),
    state: InterruptMutex<Option<State>>,
}

struct State {
    generator: Generator,
    output: [u8; OUTPUT_SIZE],
    /// How much of the output is not used yet, in bytes.
    remaining: usize,
}

impl State {
    fn next_u32(&mut self, entropy: fn(&mut [u8])) -> u32 {
        if self.remaining == 0 {
            if self.refill().is_err() {
                self.reseed(entropy);
                self.refill().expect("the generator has new entropy");
            }
            self.remaining = OUTPUT_SIZE;
        }
        let start = OUTPUT_SIZE - self.remaining;
        self.remaining -= WORD_SIZE;
        let word: &mut [u8; WORD_SIZE] = (&mut self.output[start..start + WORD_SIZE])
            .try_into()
            .expect("the slice has the size of a word");
        // Nobody can find out later which numbers were used.
        u32::from_le_bytes(core::mem::take(word))
    }

    // Many threads get here with little stack left, so it only has the values of one
    // of these functions at a time.
    #[inline(never)]
    fn refill(&mut self) -> Result<(), DrbgError> {
        self.generator.generate(&mut self.output, &[])
    }

    #[inline(never)]
    fn reseed(&mut self, entropy: fn(&mut [u8])) {
        let mut seed = [0; Generator::SEED_SIZE];
        entropy(&mut seed);
        self.generator.reseed(&seed, &[]);
        ams_crypto::clear(&mut seed);
        self.remaining = 0;
    }
}

impl Random {
    /// `entropy` must fill the buffer with random bytes. It is called with
    /// interrupts disabled.
    #[doc(alias = "GenerateRandomBytesForUninitialized")]
    pub const fn new(entropy: fn(&mut [u8])) -> Self {
        Self {
            entropy,
            state: InterruptMutex::new(None),
        }
    }

    #[doc(alias = "InitializeRandomGenerator")]
    pub fn initialize(&self) {
        let mut seed = [0; Generator::SEED_SIZE];
        (self.entropy)(&mut seed);
        *self.state.lock() = Some(State {
            generator: Generator::new(&seed, &[]),
            output: [0; OUTPUT_SIZE],
            remaining: 0,
        });
        ams_crypto::clear(&mut seed);
    }

    /// Adds new entropy, which is needed after the system has slept.
    ///
    /// # Panics
    ///
    /// Panics before [`Random::initialize`].
    #[doc(alias = "ReseedRandomGenerator")]
    pub fn reseed(&self) {
        let mut state = self.state.lock();
        let state = state.as_mut().expect("the generator is initialized");
        state.reseed(self.entropy);
    }

    fn next(&self, state: &mut Option<State>) -> u64 {
        match state {
            Some(state) => {
                let high = state.next_u32(self.entropy);
                let low = state.next_u32(self.entropy);
                u64::from(high) << 32 | u64::from(low)
            }
            None => {
                let mut value = [0; size_of::<u64>()];
                (self.entropy)(&mut value);
                u64::from_le_bytes(value)
            }
        }
    }

    #[doc(alias = "GenerateRandomU64")]
    pub fn next_u64(&self) -> u64 {
        self.next(&mut self.state.lock())
    }

    #[doc(alias = "GenerateRandom")]
    pub fn fill(&self, numbers: &mut [u64]) {
        let mut state = self.state.lock();
        numbers.fill_with(|| self.next(&mut state));
    }

    /// Returns a number between two others, which are both possible.
    #[doc(alias = "GenerateRandomRange", alias = "GenerateUniformRange")]
    pub fn range(&self, min: u64, max: u64) -> u64 {
        let mut state = self.state.lock();
        let Some(count) = (max - min).checked_add(1) else {
            return self.next(&mut state);
        };
        if state.is_none() {
            return min + self.next(&mut state) % count;
        }
        // Numbers above the last multiple would make some results more likely.
        let limit = u64::MAX / count * count;
        loop {
            let number = self.next(&mut state);
            if number < limit {
                return min + number % count;
            }
        }
    }

    /// Returns a number up to `max`, which is possible too.
    pub fn up_to(&self, max: usize) -> usize {
        self.range(0, max as u64) as usize
    }
}

impl fmt::Debug for Random {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Random(..)")
    }
}

/// A fast source of random bits, for the choice between free pages.
#[derive(Debug)]
#[doc(alias = "RandomBitGenerator")]
pub(crate) struct BitGenerator {
    generator: TinyMt,
    bits: u32,
    num_bits: u32,
}

impl BitGenerator {
    pub fn new(seed: u32) -> Self {
        Self {
            generator: TinyMt::from_seed(seed),
            bits: 0,
            num_bits: 0,
        }
    }

    fn next_bits(&mut self, count: u32) -> u64 {
        let mut result = 0;
        let mut missing = count;
        while missing != 0 {
            if self.num_bits == 0 {
                self.bits = self.generator.next_u32();
                self.num_bits = u32::BITS;
            }
            let count = missing.min(self.num_bits);
            let bits = u64::from(self.bits);
            result = result << count | bits & ((1 << count) - 1);
            self.bits = (bits >> count) as u32;
            self.num_bits -= count;
            missing -= count;
        }
        result
    }

    /// Returns the place of a set bit. The word must not be zero.
    #[doc(alias = "SelectRandomBit")]
    pub fn select_bit(&mut self, word: u64) -> u32 {
        let mut word = word;
        let mut selected = 0;
        let mut width = u64::BITS / 2;
        while width != 0 {
            let high = word >> width;
            let low = word & ((1 << width) - 1);
            if high != 0 && (low == 0 || self.next_bits(1) != 0) {
                word = high;
                selected += width;
            } else {
                word = low;
            }
            width /= 2;
        }
        selected
    }

    /// Returns a number that is smaller than `end`.
    #[doc(alias = "GenerateRandom")]
    pub fn below(&mut self, end: u64) -> u64 {
        // One more bit than needed makes all results almost equally likely.
        self.next_bits((1 + end.checked_ilog2().map_or(0, |log| log + 1)).min(u64::BITS)) % end
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

    use super::*;

    fn count(buffer: &mut [u8]) {
        static NEXT: AtomicU8 = AtomicU8::new(0);
        buffer.fill_with(|| NEXT.fetch_add(1, Relaxed));
    }

    /// Always starts with the same numbers.
    pub fn fixed() -> Random {
        let random = Random::new(|buffer| buffer.fill(7));
        random.initialize();
        random
    }

    #[test]
    fn ranges_include_their_ends() {
        let random = Random::new(count);
        for is_initialized in [false, true] {
            if is_initialized {
                random.initialize();
            }
            let mut seen = [0; 5];
            for _ in 0..1000 {
                seen[random.range(10, 14) as usize - 10] += 1;
            }
            assert!(seen.iter().all(|&count| count > 100), "{seen:?}");
            assert_eq!(random.range(3, 3), 3);
            random.range(0, u64::MAX);
        }
    }

    #[test]
    fn used_output_is_cleared() {
        let random = fixed();
        let first = random.next_u64();
        {
            let state = random.state.lock();
            let state = state.as_ref().unwrap();
            assert_eq!(state.output[..8], [0; 8]);
            assert_ne!(state.output[8..16], [0; 8]);
        }
        let again = fixed();
        assert_eq!(again.next_u64(), first);
        random.reseed();
        again.reseed();
        assert_eq!(again.next_u64(), random.next_u64());
    }
}
