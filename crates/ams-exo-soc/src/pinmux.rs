// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The functions of the pins that boot programs use.

use ams_reg::{Field, FieldSet, FieldType, Registers};
use ams_tegra::Switch;
use ams_tegra::pinmux::{
    self as regs, AuxGen1I2cPm, AuxGpioPe6Pm, AuxGpioPh6Pm, AuxPupd, AuxPwrI2cPm, AuxTristate,
    AuxUart1Pm, AuxUart2Pm, AuxUart3Pm, Pinmux,
};

use crate::fuse::HardwareType;
use crate::gpio::{Gpio, Port};

/// The pin multiplexer and the GPIO controllers.
#[derive(Debug)]
#[doc(alias = "pinmux")]
pub struct Pins<P, G> {
    pinmux: P,
    gpio: G,
}

/// Returns the setting of a pin that belongs to a device.
fn pin<V: FieldType>(
    field: Field<Pinmux, V>,
    function: V,
    pull: AuxPupd,
    tristate: AuxTristate,
    input: Switch,
) -> FieldSet<Pinmux> {
    field.value(function)
        | regs::AUX_PUPD.value(pull)
        | regs::AUX_TRISTATE.value(tristate)
        | regs::AUX_E_INPUT.value(input)
}

fn output<V: FieldType>(field: Field<Pinmux, V>, function: V, pull: AuxPupd) -> FieldSet<Pinmux> {
    pin(
        field,
        function,
        pull,
        AuxTristate::Passthrough,
        Switch::Disable,
    )
}

fn input<V: FieldType>(field: Field<Pinmux, V>, function: V, pull: AuxPupd) -> FieldSet<Pinmux> {
    pin(
        field,
        function,
        pull,
        AuxTristate::Passthrough,
        Switch::Enable,
    )
}

impl<P: Registers<Pinmux>, G: Registers<Gpio>> Pins<P, G> {
    pub const fn new(pinmux: P, gpio: G) -> Self {
        Self { pinmux, gpio }
    }

    pub const fn pinmux(&self) -> &P {
        &self.pinmux
    }

    pub const fn gpio(&self) -> &G {
        &self.gpio
    }

    /// Makes pins inputs of the GPIO controller.
    fn make_input(&self, port: Port, pins: u32) {
        self.gpio.set_bits(port.config(), pins);
        self.gpio.clear_bits(port.output_enable(), pins);
    }

    /// Configures the pins that depend on the console type.
    #[doc(alias = "SetupFirst")]
    pub fn setup_first(&self, hardware: HardwareType) {
        let has_joy_con_rails = match hardware {
            HardwareType::Icosa | HardwareType::Iowa | HardwareType::Aula => true,
            HardwareType::Hoag | HardwareType::Calcio => false,
            HardwareType::Copper | HardwareType::Undefined => return,
        };

        if has_joy_con_rails {
            self.pinmux.write_fields(
                regs::AUX_UART2_TX,
                output(regs::AUX_UART2_PM, AuxUart2Pm::Uartb, AuxPupd::None),
            );
            self.pinmux.write_fields(
                regs::AUX_UART3_TX,
                output(regs::AUX_UART3_PM, AuxUart3Pm::Uartc, AuxPupd::None),
            );
            self.gpio.set_bits(Port::G.config(), 1 << 0);
            self.gpio.set_bits(Port::D.config(), 1 << 1);
            self.gpio.clear_bits(Port::G.output_enable(), 1 << 0);
            self.gpio.clear_bits(Port::D.output_enable(), 1 << 1);
        }

        self.pinmux.write_fields(
            regs::AUX_GPIO_PE6,
            input(regs::AUX_GPIO_PE6_PM, AuxGpioPe6Pm::Rsvd0, AuxPupd::None),
        );
        self.pinmux.write_fields(
            regs::AUX_GPIO_PH6,
            input(regs::AUX_GPIO_PH6_PM, AuxGpioPh6Pm::Rsvd0, AuxPupd::None),
        );
        self.gpio.set_bits(Port::E.config(), 1 << 6);
        self.gpio.set_bits(Port::H.config(), 1 << 6);
        self.gpio.clear_bits(Port::E.output_enable(), 1 << 6);
        self.gpio.clear_bits(Port::H.output_enable(), 1 << 6);
    }

    #[doc(alias = "SetupUartA")]
    pub fn setup_uart_a(&self) {
        let (field, uart) = (regs::AUX_UART1_PM, AuxUart1Pm::Uarta);
        self.pinmux
            .write_fields(regs::AUX_UART1_TX, output(field, uart, AuxPupd::None));
        self.pinmux
            .write_fields(regs::AUX_UART1_RX, input(field, uart, AuxPupd::PullUp));
        self.pinmux
            .write_fields(regs::AUX_UART1_RTS, output(field, uart, AuxPupd::None));
        self.pinmux
            .write_fields(regs::AUX_UART1_CTS, input(field, uart, AuxPupd::PullDown));
    }

    #[doc(alias = "SetupUartB")]
    pub fn setup_uart_b(&self) {
        let (field, uart) = (regs::AUX_UART2_PM, AuxUart2Pm::Uartb);
        self.pinmux
            .write_fields(regs::AUX_UART2_TX, output(field, uart, AuxPupd::None));
        self.pinmux
            .write_fields(regs::AUX_UART2_RX, input(field, uart, AuxPupd::None));
        self.pinmux
            .write_fields(regs::AUX_UART2_RTS, output(field, uart, AuxPupd::None));
        self.pinmux
            .write_fields(regs::AUX_UART2_CTS, input(field, uart, AuxPupd::None));
        self.gpio.clear_bits(Port::G.config(), 0b1111);
    }

    #[doc(alias = "SetupUartC")]
    pub fn setup_uart_c(&self) {
        let (field, uart) = (regs::AUX_UART3_PM, AuxUart3Pm::Uartc);
        let receive = pin(
            field,
            uart,
            AuxPupd::None,
            AuxTristate::Tristate,
            Switch::Enable,
        );
        self.pinmux
            .write_fields(regs::AUX_UART3_TX, output(field, uart, AuxPupd::None));
        self.pinmux.write_fields(regs::AUX_UART3_RX, receive);
        self.pinmux
            .write_fields(regs::AUX_UART3_RTS, output(field, uart, AuxPupd::PullDown));
        self.pinmux.write_fields(regs::AUX_UART3_CTS, receive);
        self.gpio.set_bits(Port::G.output_enable(), 1 << 0);
        self.gpio.read(Port::G.output_enable());
        self.gpio.clear_bits(Port::D.config(), 1 << 1);
        self.gpio.read(Port::D.config());
    }

    #[doc(alias = "SetupI2c1")]
    pub fn setup_i2c1(&self) {
        let i2c = input(regs::AUX_GEN1_I2C_PM, AuxGen1I2cPm::I2c1, AuxPupd::None);
        self.pinmux.write_fields(regs::AUX_GEN1_I2C_SCL, i2c);
        self.pinmux.write_fields(regs::AUX_GEN1_I2C_SDA, i2c);
    }

    #[doc(alias = "SetupI2c5")]
    pub fn setup_i2c5(&self) {
        let i2c = input(regs::AUX_PWR_I2C_PM, AuxPwrI2cPm::I2cpmu, AuxPupd::None);
        self.pinmux.write_fields(regs::AUX_PWR_I2C_SCL, i2c);
        self.pinmux.write_fields(regs::AUX_PWR_I2C_SDA, i2c);
    }

    #[doc(alias = "SetupVolumeButton")]
    pub fn setup_volume_buttons(&self) {
        self.make_input(Port::X, 1 << 6 | 1 << 7);
    }

    #[doc(alias = "SetupHomeButton")]
    pub fn setup_home_button(&self) {
        self.make_input(Port::Y, 1 << 1);
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::Bus;

    use super::*;

    #[test]
    fn writes_upstreams_values() {
        let bus = Bus::new();
        let gpio = bus.block("gpio");
        gpio.preset(Port::G.config(), 0xFF);
        let pins = Pins::new(bus.block("pinmux"), gpio);

        pins.setup_uart_a();
        assert_eq!(
            bus.take_writes(),
            [
                ("pinmux", 0x30E4, 0x00),
                ("pinmux", 0x30E8, 0x48),
                ("pinmux", 0x30EC, 0x00),
                ("pinmux", 0x30F0, 0x44)
            ]
        );
        pins.setup_uart_b();
        assert_eq!(
            bus.take_writes(),
            [
                ("pinmux", 0x30F4, 0x00),
                ("pinmux", 0x30F8, 0x40),
                ("pinmux", 0x30FC, 0x00),
                ("pinmux", 0x3100, 0x40),
                ("gpio", 0x108, 0xF0)
            ]
        );
        pins.setup_uart_c();
        assert_eq!(
            bus.take_writes(),
            [
                ("pinmux", 0x3104, 0x00),
                ("pinmux", 0x3108, 0x50),
                ("pinmux", 0x310C, 0x04),
                ("pinmux", 0x3110, 0x50),
                ("gpio", 0x118, 1),
                ("gpio", 0x00C, 0)
            ]
        );
        pins.setup_i2c5();
        assert_eq!(
            bus.take_writes(),
            [("pinmux", 0x30DC, 0x40), ("pinmux", 0x30E0, 0x40)]
        );
    }

    #[test]
    fn first_setup_depends_on_the_console() {
        let bus = Bus::new();
        let pins = Pins::new(bus.block("pinmux"), bus.block("gpio"));
        pins.setup_first(HardwareType::Undefined);
        assert!(bus.take_writes().is_empty());
        pins.setup_first(HardwareType::Calcio);
        assert_eq!(bus.take_writes().len(), 6);
        pins.setup_first(HardwareType::Aula);
        assert_eq!(bus.take_writes().len(), 12);
    }
}
