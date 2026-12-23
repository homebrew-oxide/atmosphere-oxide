// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The battery charger on the first I2C bus.

use crate::i2c::I2cBus;

/// <https://www.ti.com/lit/ds/symlink/bq24193.pdf>
const BQ24193: u8 = 0x6B;
const INPUT_SOURCE_CONTROL: u8 = 0x00;
const EN_HIZ: u8 = 1 << 7;

#[derive(Debug)]
#[doc(alias = "charger")]
pub struct Charger<I> {
    bus: I,
}

impl<I: I2cBus> Charger<I> {
    pub const fn new(bus: I) -> Self {
        Self { bus }
    }

    /// Returns true if the charger takes no power from its input.
    #[doc(alias = "IsHiZMode")]
    pub fn is_high_impedance(&self) -> bool {
        self.bus.query_byte(BQ24193, INPUT_SOURCE_CONTROL) & EN_HIZ != 0
    }

    #[doc(alias = "EnterHiZMode")]
    #[doc(alias = "ExitHiZMode")]
    pub fn set_high_impedance(&self, enable: bool) {
        let control = self.bus.query_byte(BQ24193, INPUT_SOURCE_CONTROL) & !EN_HIZ;
        let enable = if enable { EN_HIZ } else { 0 };
        // Like upstream, there is nothing to do if the charger does not answer.
        let _ = self
            .bus
            .send_byte(BQ24193, INPUT_SOURCE_CONTROL, control | enable);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i2c::fake::FakeBus;

    #[test]
    fn changes_only_its_bit() {
        let bus = FakeBus::with(&[((BQ24193, 0), 0x3F)]);
        let charger = Charger::new(&bus);
        charger.set_high_impedance(true);
        assert!(charger.is_high_impedance());
        charger.set_high_impedance(false);
        assert!(!charger.is_high_impedance());
        assert_eq!(*bus.writes.borrow(), [(0x6B, 0, 0xBF), (0x6B, 0, 0x3F)]);
    }
}
