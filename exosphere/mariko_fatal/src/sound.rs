// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The sound chip, which would repeat the last sound for ever.

use ams_exo_soc::gpio::{Gpio, Port};
use ams_exo_soc::i2c::I2cBus;
use ams_reg::Registers;
use ams_util::Timer;

#[doc(alias = "I2cAddressMaxAlc5639")]
const ALC5639: u8 = 0x1C;

const SPEAKER_VOLUME: u8 = 0x01;
const HEADPHONE_VOLUME: u8 = 0x02;
const POWER_CONTROL_1: u8 = 0x61;
const POWER_CONTROL_6: u8 = 0x66;

/// Mutes both channels.
const MUTE: u16 = 0xC8C8;

/// The pin of the chip's power supply.
const SUPPLY: u32 = 1 << 4;

/// Turns the sound off.
#[doc(alias = "StopSound")]
pub fn stop_sound(i2c1: &impl I2cBus, gpio: &impl Registers<Gpio>, timer: &impl Timer) {
    // If the chip does not answer, there is still its supply.
    let write = |register, value: u16| _ = i2c1.send(ALC5639, register, &value.to_le_bytes());
    write(SPEAKER_VOLUME, MUTE);
    write(HEADPHONE_VOLUME, MUTE);
    for register in POWER_CONTROL_1..=POWER_CONTROL_6 {
        write(register, 0);
    }

    gpio.set_bits(Port::Z.config(), SUPPLY);
    gpio.set_bits(Port::Z.output_enable(), SUPPLY);
    timer.wait_us(200_000);
    gpio.clear_bits(Port::Z.output(), SUPPLY);
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use ams_exo_mock::{Bus, Event};
    use ams_exo_soc::i2c::TransferError;

    use super::*;

    struct BrokenChip(RefCell<Vec<(u8, u8, Vec<u8>)>>);

    impl I2cBus for BrokenChip {
        fn query(&self, _: u8, _: u8, _: &mut [u8]) -> Result<(), TransferError> {
            unreachable!()
        }

        fn send(&self, device: u8, register: u8, data: &[u8]) -> Result<(), TransferError> {
            self.0.borrow_mut().push((device, register, data.to_vec()));
            Err(TransferError)
        }
    }

    #[test]
    fn turns_the_chip_off_even_if_it_does_not_answer() {
        let bus = Bus::new();
        let gpio = bus.block("gpio");
        gpio.preset(Port::Z.config(), 0x01);
        gpio.preset(Port::Z.output(), 0xFF);
        let chip = BrokenChip(RefCell::default());
        stop_sound(&chip, &gpio, &bus.timer());

        let muted = [(0x01, 0xC8), (0x02, 0xC8)];
        let off = (0x61..=0x66).map(|register| (register, 0));
        let expected = muted.into_iter().chain(off);
        let expected = expected.map(|(register, byte)| (0x1C, register, [byte; 2].to_vec()));
        assert_eq!(chip.0.take(), expected.collect::<Vec<_>>());
        assert_eq!(
            bus.take(),
            [
                Event::Write("gpio", 0x604, 0x11),
                Event::Write("gpio", 0x614, 0x10),
                Event::Wait(200_000),
                Event::Write("gpio", 0x624, 0xEF),
            ]
        );
    }
}
