// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Random bytes for the normal world.

use core::fmt;

use ams_exo_se::SecurityEngine;
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_soc::DmaMemory;
use ams_reg::Registers;

/// The most bytes that a call can return in its registers.
pub(crate) const MAX_RANDOM_BYTES: usize = 7 * 8;

/// Random bytes for calls that come while another call uses the engine.
pub(crate) struct RandomCache {
    bytes: &'static mut [u8; 0x400],
    /// All bytes in front of this were given out.
    next: usize,
    /// The normal world has all bytes up to the last possible start.
    is_empty: bool,
}

impl fmt::Debug for RandomCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RandomCache")
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

impl RandomCache {
    pub fn new(bytes: &'static mut [u8; 0x400]) -> Self {
        Self {
            bytes,
            next: 0,
            is_empty: true,
        }
    }

    /// Replaces the bytes that were given out.
    #[doc(alias = "RefillRandomCache")]
    pub fn refill<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
        &mut self,
        engine: &mut SecurityEngine<R, M>,
    ) {
        let used = match self.is_empty {
            true => self.bytes.len(),
            false => self.next,
        };
        engine.random_bytes(&mut self.bytes[..used]);
        self.next = 0;
        self.is_empty = false;
    }

    /// Replaces all bytes.
    #[doc(alias = "FillRandomCache")]
    pub fn fill<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
        &mut self,
        engine: &mut SecurityEngine<R, M>,
    ) {
        self.is_empty = true;
        self.refill(engine);
    }

    /// Fills `output`, which has at most [`MAX_RANDOM_BYTES`]. Starts again at
    /// the first byte if no call has refilled the cache for too long.
    #[doc(alias = "GetRandomFromCache")]
    pub fn take(&mut self, output: &mut [u8]) {
        output.copy_from_slice(&self.bytes[self.next..][..output.len()]);
        self.next += output.len();
        if self.next + MAX_RANDOM_BYTES >= self.bytes.len() {
            self.next = 0;
            self.is_empty = true;
        }
    }
}
