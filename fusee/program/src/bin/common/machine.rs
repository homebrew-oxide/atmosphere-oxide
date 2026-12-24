// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The registers and the memory of the boot processor.

use ams_exo_soc::avp_cache::BpmpCache;
use ams_exo_soc::{IdentityMemory, SystemTimer};
use ams_fusee_program::platform::{Location, Platform};
use ams_reg::{Block, Mmio};
use ams_tegra::avp_cache::{self, AvpCache};
use ams_tegra::timer;

static TIMER: SystemTimer<Mmio<timer::Timer>> =
    // SAFETY: The timer is always there. Drivers only read the counter.
    SystemTimer::new(unsafe { Mmio::new(0x6000_5000) });

/// The boot processor, which runs without address translation.
#[derive(Clone, Copy)]
pub struct Machine(());

impl Machine {
    /// # Safety
    ///
    /// The program must run on the boot processor, and nobody else may use the
    /// devices at the same time as the drivers of this program. The drivers are
    /// trusted with all of the memory.
    pub const unsafe fn new() -> Self {
        Self(())
    }
}

impl Platform for Machine {
    type Io<B: Block> = Mmio<B>;
    type Memory = IdentityMemory<BpmpCache<Mmio<AvpCache>>>;
    type Timer = &'static SystemTimer<Mmio<timer::Timer>>;

    fn registers<B: Block>(&self, location: Location<B>) -> Mmio<B> {
        // SAFETY: A location has the address of such registers. `new` promises
        // the rest.
        unsafe { Mmio::new(location.address()) }
    }

    fn timer(&self) -> Self::Timer {
        &TIMER
    }

    fn memory(&self) -> Self::Memory {
        // SAFETY: As for `registers`.
        let cache = BpmpCache::new(unsafe { Mmio::new(avp_cache::PHYSICAL_ADDRESS) });
        // SAFETY: There is no address translation.
        unsafe { IdentityMemory::new(cache) }
    }
}

/// The compiler calls this for each fence. There is nothing to do, because this
/// processor makes all accesses in their order.
//
// SAFETY: This is the function that the name stands for.
#[unsafe(no_mangle)]
extern "C" fn __sync_synchronize() {}
