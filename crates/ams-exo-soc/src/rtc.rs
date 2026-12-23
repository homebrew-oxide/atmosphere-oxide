// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The clock of the MAX77620, which keeps the time while the console is off.

use crate::i2c::I2cBus;

const MAX77620_RTC: u8 = 0x68;
const UPDATE0: u8 = 0x04;
const UPDATE0_WRITE: u8 = 1 << 0;
const UPDATE0_READ: u8 = 1 << 4;
const ALARM1_SEC: u8 = 0x0E;
const ALARM2_DATE: u8 = 0x1B;
const ALARM_ENABLE: u8 = 1 << 7;

/// Turns off both alarms, so that they cannot start the console.
#[doc(alias = "StopAlarm")]
pub fn stop_alarm(bus: &impl I2cBus) {
    // Like upstream, there is nothing to do if the clock does not answer.
    let _ = bus.send_byte(MAX77620_RTC, UPDATE0, UPDATE0_READ);
    for register in ALARM1_SEC..=ALARM2_DATE {
        let value = bus.query_byte(MAX77620_RTC, register);
        let _ = bus.send_byte(MAX77620_RTC, register, value & !ALARM_ENABLE);
    }
    let _ = bus.send_byte(MAX77620_RTC, UPDATE0, UPDATE0_WRITE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i2c::fake::FakeBus;

    #[test]
    fn stops_both_alarms() {
        let bus = FakeBus::with(&[((0x68, 0x0E), 0x9F), ((0x68, 0x1B), 0x80)]);
        stop_alarm(&bus);
        let writes = bus.writes.borrow();
        assert_eq!(writes.len(), 16);
        assert_eq!(writes[0], (0x68, 0x04, 0x10));
        assert_eq!(writes[1], (0x68, 0x0E, 0x1F));
        assert_eq!(writes[14], (0x68, 0x1B, 0x00));
        assert_eq!(writes[15], (0x68, 0x04, 0x01));
    }
}
