// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Text output over a serial port.

use core::fmt::{self, Write};

use ams_reg::Registers;
use ams_tegra::clkrst::ClkRst;
use ams_tegra::pinmux::Pinmux;
use ams_util::Timer;

use crate::clkrst::{ClockController, Device};
use crate::gpio::Gpio;
use crate::pinmux::Pins;
use crate::uart::{Port, SerialPorts, Uart};

#[doc(alias = "DefaultBaudRate")]
pub const DEFAULT_BAUD_RATE: u32 = 115_200;

/// A log that drops everything until it is set up.
#[derive(Debug)]
#[doc(alias = "log")]
pub struct Log<R, T> {
    ports: SerialPorts<R, T>,
    port: Option<Port>,
}

impl<R: Registers<Uart>, T: Timer> Log<R, T> {
    pub const fn new(ports: SerialPorts<R, T>) -> Self {
        Self { ports, port: None }
    }

    /// Uses a port that somebody has set up already.
    pub const fn with_open_port(ports: SerialPorts<R, T>, port: Port) -> Self {
        Self {
            ports,
            port: Some(port),
        }
    }

    /// Sets up the port and starts to send text to it.
    #[doc(alias = "Initialize")]
    pub fn initialize(
        &mut self,
        port: Port,
        baud_rate: u32,
        inverted: bool,
        pins: &Pins<impl Registers<Pinmux>, impl Registers<Gpio>>,
        clocks: &ClockController<impl Registers<ClkRst>>,
    ) {
        // The official firmware expects that the debug port works.
        pins.setup_uart_a();
        clocks.enable(Device::UartA);
        match port {
            Port::A => {}
            Port::B => {
                pins.setup_uart_b();
                clocks.enable(Device::UartB);
            }
            Port::C => {
                pins.setup_uart_c();
                clocks.enable(Device::UartC);
            }
        }
        self.ports.initialize(port, baud_rate, inverted);
        self.port = Some(port);
    }

    /// Stops sending text.
    #[doc(alias = "Finalize")]
    pub fn finalize(&mut self) {
        self.port = None;
    }

    #[doc(alias = "SendText")]
    pub fn send_text(&self, text: &[u8]) {
        if let Some(port) = self.port {
            self.ports.send_text(port, text);
        }
    }

    #[doc(alias = "Flush")]
    pub fn flush(&self) {
        if let Some(port) = self.port {
            self.ports.wait_flush(port);
        }
    }

    /// Writes data as lines of 32 bytes.
    #[doc(alias = "Dump")]
    pub fn dump(&mut self, data: &[u8]) -> fmt::Result {
        for (index, line) in data.chunks(0x20).enumerate() {
            write!(self, "{:03x}| ", index * 0x20)?;
            for byte in line {
                write!(self, "{byte:02x} ")?;
            }
            self.write_char('\n')?;
        }
        Ok(())
    }
}

impl<R: Registers<Uart>, T: Timer> Write for Log<R, T> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.send_text(text.as_bytes());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::string::String;

    use ams_exo_mock::Bus;

    use super::*;
    use crate::uart::LSR;

    #[test]
    fn sends_text_once_it_is_set_up() {
        let bus = Bus::new();
        let registers = bus.block("uart");
        registers.preset(LSR, 0x40);
        let mut log = Log::new(SerialPorts::new(registers, bus.timer()));
        log.dump(&[1]).unwrap();
        assert!(bus.take_writes().is_empty());

        let pins = Pins::new(bus.block("pinmux"), bus.block("gpio"));
        let clocks = ClockController::new(bus.block("car"));
        log.initialize(Port::DEBUG, DEFAULT_BAUD_RATE, false, &pins, &clocks);
        bus.take();

        log.dump(&[0xAB; 0x21]).unwrap();
        let text: String = bus
            .take_writes()
            .iter()
            .map(|write| char::from(write.2 as u8))
            .collect();
        let expected = std::format!("000| {}\r\n020| ab \r\n", "ab ".repeat(32));
        assert_eq!(text, expected);

        log.finalize();
        log.send_text(b"a");
        assert!(bus.take_writes().is_empty());
    }
}
