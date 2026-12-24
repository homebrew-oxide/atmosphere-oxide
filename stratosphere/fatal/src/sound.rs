// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_dd::DeviceCode;
use ams_gpio::{Direction, Pad, Value, device_code};
use ams_os::{expect_success, thread};
use ams_results::Result;
use ams_util::TimeSpan;
use nx_services::i2c::{Device, I2c, TransactionOption};
use nx_sf::Transport;

/// Registers of the audio codec with their new values, which turn off the speakers, the headphones
/// and all power of the chip.
const CODEC_VALUES: [(u8, u16); 8] = [
    (0x01, 0xC8C8),
    (0x02, 0xC8C8),
    (0x61, 0),
    (0x62, 0),
    (0x63, 0),
    (0x64, 0),
    (0x65, 0),
    (0x66, 0),
];

/// Turns the audio codec off, so that the last sound of a program does not go on.
#[doc(alias = "StopSoundTask")]
pub fn stop_sound<P: Pad, T: Transport>(
    i2c: &I2c<T>,
    open_pad: impl FnOnce(DeviceCode) -> Result<P>,
) {
    if let Ok(codec) = i2c.open_session(Device::ALC5639) {
        for (register, value) in CODEC_VALUES {
            let [low, high] = value.to_le_bytes();
            let _ = codec.send_auto(TransactionOption::ALL, &[register, low, high]);
        }
    }

    if let Ok(power) = open_pad(device_code::CODEC_LDO_EN_TEMP) {
        expect_success(power.set_direction(Direction::Output));
        thread::sleep(TimeSpan::from_millis(200));
        expect_success(power.set_value(Value::Low));
    }
}
