// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use nx_services::ServiceManager;
use nx_services::clkrst::ClockResetManager;
use nx_services::pcv::{Module, PowerClockVoltage};
use nx_sf::{Result, Transport};

/// The modules with their clock rates in Hz.
const RATES: [(Module, u32); 3] = [
    (Module::CPU_BUS, 1_020_000_000),
    (Module::GPU, 307_200_000),
    (Module::EMC, 1_331_200_000),
];

/// The service that sets clocks, which is another one since 8.0.0.
#[derive(Debug)]
pub enum Clocks<T: Transport> {
    Modules(PowerClockVoltage<T>),
    Sessions(ClockResetManager<T>),
}

impl<T: Transport> Clocks<T> {
    pub fn open(services: &ServiceManager<T>) -> Result<Self> {
        match services.version().at_least(8, 0, 0) {
            true => ClockResetManager::open(services).map(Self::Sessions),
            false => PowerClockVoltage::open(services).map(Self::Modules),
        }
    }

    #[doc(alias = "AdjustClockForModule")]
    fn set_rate(&self, module: Module, hz: u32) -> Result<()> {
        match self {
            Self::Modules(service) => service.set_clock_rate(module, hz),
            Self::Sessions(service) => service.open_session(module.id()?, 3)?.set_clock_rate(hz),
        }
    }

    /// Sets all clocks to the rates for a crash. The first error ends this.
    #[doc(alias = "AdjustClockTask")]
    pub fn adjust(&self) -> Result<()> {
        let mut rates = RATES.iter();
        rates.try_for_each(|&(module, hz)| self.set_rate(module, hz))
    }
}
