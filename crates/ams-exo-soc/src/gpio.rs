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
    pub const fn config(self) -> Register<Gpio> {
        self.register(0x00)
    }

    pub const fn output_enable(self) -> Register<Gpio> {
        self.register(0x10)
    }

    pub const fn output(self) -> Register<Gpio> {
        self.register(0x20)
    }

    pub const fn input(self) -> Register<Gpio> {
        self.register(0x30)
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
    }
}
