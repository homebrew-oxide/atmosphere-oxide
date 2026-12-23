// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Registers of the general purpose pins.

use ams_reg::{Register, registers};

registers! {
    /// The eight GPIO controllers.
    pub block Gpio: 0x1000;
}

/// A group of eight pins. Four of them share a controller.
#[rustfmt::skip]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "GpioPadPort")]
pub enum Port {
    A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P,
    Q, R, S, T, U, V, W, X, Y, Z, Aa, Bb, Cc, Dd, Ee, Ff,
}

impl Port {
    const fn register(self, offset: usize) -> Register<Gpio> {
        let index = self as usize;
        Register::new(index / 4 * 0x100 + offset + index % 4 * 4)
    }

    /// Returns the register that takes pins away from their special function.
    #[doc(alias = "GPIO_CNF")]
    pub const fn config(self) -> Register<Gpio> {
        self.register(0x00)
    }

    #[doc(alias = "GPIO_OE")]
    pub const fn output_enable(self) -> Register<Gpio> {
        self.register(0x10)
    }

    #[doc(alias = "GPIO_OUT")]
    pub const fn output(self) -> Register<Gpio> {
        self.register(0x20)
    }

    #[doc(alias = "GPIO_IN")]
    pub const fn input(self) -> Register<Gpio> {
        self.register(0x30)
    }

    /// Returns the register with the level or edge that triggers interrupts.
    #[doc(alias = "GPIO_INT_LVL")]
    pub const fn interrupt_level(self) -> Register<Gpio> {
        self.register(0x60)
    }
}

/// One of the eight pins of a port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "InternalGpioPadNumber")]
pub struct Pin {
    port: Port,
    index: u32,
}

impl Pin {
    /// # Panics
    ///
    /// Panics if a port does not have so many pins.
    pub const fn new(port: Port, index: u32) -> Self {
        assert!(index < 8);
        Self { port, index }
    }

    pub const fn port(self) -> Port {
        self.port
    }

    /// Returns the number of the bit for this pin in the registers of the port.
    pub const fn index(self) -> u32 {
        self.index
    }

    /// Returns the register and the value that change the bit of this pin, but
    /// not those of the other pins.
    #[doc(alias = "SetMaskedBit")]
    pub const fn masked_write(
        self,
        register: Register<Gpio>,
        is_set: bool,
    ) -> (Register<Gpio>, u32) {
        let value = 1 << (8 + self.index) | (is_set as u32) << self.index;
        (register.add(0x80), value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_have_the_offsets_that_upstream_writes() {
        assert_eq!(Port::D.config().offset(), 0x00C);
        assert_eq!(Port::D.output_enable().offset(), 0x01C);
        assert_eq!(Port::G.config().offset(), 0x108);
        assert_eq!(Port::H.output_enable().offset(), 0x11C);
        assert_eq!(Port::X.config().offset(), 0x50C);
        assert_eq!(Port::Y.output_enable().offset(), 0x610);
        assert_eq!(Port::Ff.input().offset(), 0x73C);
        assert_eq!(Port::Ff.interrupt_level().offset(), 0x76C);
    }

    #[test]
    fn masked_writes_change_one_bit() {
        let pin = Pin::new(Port::Cc, 5);
        let (register, value) = pin.masked_write(pin.port().output(), true);
        assert_eq!((register.offset(), value), (0x7A0, 0x2020));
        let (_, value) = pin.masked_write(pin.port().output(), false);
        assert_eq!(value, 0x2000);
    }
}
