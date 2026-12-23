// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Random bytes for the normal world.

use core::fmt;

use ams_exo_se::SecurityEngine;
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_soc::DmaMemory;
use ams_reg::Registers;

use super::{Arguments, CallError};
use crate::Monitor;
use crate::platform::Platform;

#[doc(alias = "RandomBytesCacheSize")]
const RANDOM_CACHE_SIZE: usize = 0x400;
/// The most bytes that a call can return in its registers.
pub(crate) const MAX_RANDOM_BYTES: usize = 7 * 8;

/// Random bytes for calls that come while another call uses the engine.
pub(crate) struct RandomCache {
    bytes: &'static mut [u8],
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
    /// A cache without memory. The boot has another use for the memory, so it
    /// comes later.
    pub const fn new() -> Self {
        Self {
            bytes: &mut [],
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

impl<P: Platform> Monitor<P> {
    #[doc(alias = "SmcGenerateRandomBytes")]
    #[doc(alias = "GenerateRandomBytesImpl")]
    pub(super) fn generate_random_bytes(
        &mut self,
        arguments: &mut Arguments,
    ) -> Result<(), CallError> {
        let mut buffer = [0; MAX_RANDOM_BYTES];
        let bytes = output(&mut buffer, arguments)?;
        self.devices.engine.random_bytes(bytes);
        arguments.set_output(bytes);
        Ok(())
    }

    /// Uses older bytes if another call has the security engine.
    #[doc(alias = "SmcGenerateRandomBytesNonBlocking")]
    pub(super) fn generate_random_bytes_non_blocking(
        &mut self,
        arguments: &mut Arguments,
    ) -> Result<(), CallError> {
        if self.is_engine_locked {
            let mut buffer = [0; MAX_RANDOM_BYTES];
            let bytes = output(&mut buffer, arguments)?;
            self.random.take(bytes);
            arguments.set_output(bytes);
            return Ok(());
        }
        let result = self.generate_random_bytes(arguments);
        self.random.refill(&mut self.devices.engine);
        result
    }

    /// Gives memory to the cache and fills it. The normal world must not run
    /// before that.
    #[doc(alias = "FillRandomCache")]
    pub fn set_random_cache(&mut self, memory: &'static mut [u8; RANDOM_CACHE_SIZE]) {
        self.random.bytes = memory;
        self.random.fill(&mut self.devices.engine);
    }
}

/// Returns as much of the buffer as the call asks for.
fn output<'a>(
    buffer: &'a mut [u8; MAX_RANDOM_BYTES],
    arguments: &Arguments,
) -> Result<&'a mut [u8], CallError> {
    let size = usize::try_from(arguments.0[1]).ok();
    size.and_then(|size| buffer.get_mut(..size))
        .ok_or(CallError::InvalidArgument)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::testing::Setup;

    fn call(setup: &mut Setup, id: u64, size: u64) -> (u64, [u64; 7]) {
        let mut arguments = Arguments([id, size, 0, 0, 0, 0, 0, 0]);
        let call_type = if id == NON_BLOCKING { 1 } else { 0 };
        assert_eq!(setup.monitor.handle_call(call_type, &mut arguments), None);
        let [result, output @ ..] = arguments.0;
        (result, output)
    }

    const BLOCKING: u64 = 0xC300_0006;
    const NON_BLOCKING: u64 = 0xC300_0005;

    #[test]
    fn fills_registers() {
        let mut setup = Setup::erista();
        setup.monitor.platform.core = 3;
        let memory = Box::leak(Box::new([0; RANDOM_CACHE_SIZE]));
        setup.monitor.set_random_cache(memory);
        for id in [BLOCKING, NON_BLOCKING] {
            let (result, output) = call(&mut setup, id, 56);
            assert_eq!(result, 0);
            assert!(output.iter().all(|word| *word != 0));
            let (_, output) = call(&mut setup, id, 9);
            assert_eq!(output[1] >> 8, 0);
            assert_eq!(output[2..], [0; 5]);
            assert_eq!(call(&mut setup, id, 57), (2, [57, 0, 0, 0, 0, 0, 0]));
        }
    }

    #[test]
    fn does_not_wait_for_the_engine() {
        let mut setup = Setup::erista();
        setup.monitor.platform.core = 3;
        let memory = Box::leak(Box::new([0; RANDOM_CACHE_SIZE]));
        setup.monitor.set_random_cache(memory);
        setup.monitor.is_engine_locked = true;
        assert_eq!(call(&mut setup, BLOCKING, 8).0, 3);
        let mut known = HashSet::new();
        for _ in 0..18 {
            let (result, output) = call(&mut setup, NON_BLOCKING, 56);
            assert_eq!(result, 0);
            assert!(known.insert(output));
        }
        setup.monitor.is_engine_locked = false;
        call(&mut setup, NON_BLOCKING, 0);
        setup.monitor.is_engine_locked = true;
        for _ in 0..18 {
            assert!(known.insert(call(&mut setup, NON_BLOCKING, 56).1));
        }
    }
}
