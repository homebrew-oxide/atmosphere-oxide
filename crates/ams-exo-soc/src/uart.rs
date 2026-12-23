// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Serial ports, for log output.

use ams_reg::{Register, Registers, registers};
use ams_util::Timer;
use bitflags::bitflags;

registers! {
    /// All serial ports. The offsets are those of the first port.
    pub block Uart: 0x1000;

    THR: u8 = 0x00;
    RBR = 0x00;
    DLL = 0x00;
    IER = 0x04;
    DLH = 0x04;
    IIR = 0x08;
    FCR = 0x08;
    LCR = 0x0C;
    MCR = 0x10;
    LSR = 0x14;
    MSR = 0x18;
    SPR = 0x1C;
    IRDA_CSR = 0x20;
    RX_FIFO_CFG = 0x24;
    MIE = 0x28;
    VENDOR_STATUS = 0x2C;
    ASR = 0x3C;
}

bitflags! {
    /// The content of [`LSR`].
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[doc(alias = "UartLineStatus")]
    pub struct LineStatus: u32 {
        const RECEIVER_DATA_READY = 1 << 0;
        const RECEIVER_OVERRUN = 1 << 1;
        const PARITY_ERROR = 1 << 2;
        const FRAMING_ERROR = 1 << 3;
        const BREAK = 1 << 4;
        const TRANSMIT_HOLDING_EMPTY = 1 << 5;
        const TRANSMITTER_EMPTY = 1 << 6;
        const RECEIVE_FIFO_ERROR = 1 << 7;
        const TRANSMIT_FIFO_FULL = 1 << 8;
        const RECEIVE_FIFO_EMPTY = 1 << 9;
    }

    /// The content of [`LCR`].
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[doc(alias = "UartLineControl")]
    pub struct LineControl: u32 {
        const WORD_LENGTH_8 = 0b11;
        const TWO_STOP_BITS = 1 << 2;
        const PARITY = 1 << 3;
        const EVEN_PARITY = 1 << 4;
        const FORCE_PARITY = 1 << 5;
        const SEND_BREAK = 1 << 6;
        /// Replaces the first two registers with the divisor.
        const DIVISOR_LATCH_ACCESS = 1 << 7;
    }

    /// The content of [`FCR`].
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[doc(alias = "UartFifoControl")]
    pub struct FifoControl: u32 {
        const ENABLE = 1 << 0;
        const CLEAR_RECEIVE = 1 << 1;
        const CLEAR_TRANSMIT = 1 << 2;
        const DMA_MODE_1 = 1 << 3;
    }

    /// The content of [`IRDA_CSR`].
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[doc(alias = "UartIrDAPulseCodingCSR")]
    pub struct Inversion: u32 {
        const RECEIVE = 1 << 0;
        const TRANSMIT = 1 << 1;
        const CTS = 1 << 2;
        const RTS = 1 << 3;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "uart::Port")]
pub enum Port {
    A,
    B,
    C,
}

impl Port {
    /// The pads on the main board.
    #[doc(alias = "Port_ReservedDebug")]
    pub const DEBUG: Self = Self::A;
    #[doc(alias = "Port_RightJoyCon")]
    pub const RIGHT_JOY_CON: Self = Self::B;
    #[doc(alias = "Port_LeftJoyCon")]
    pub const LEFT_JOY_CON: Self = Self::C;

    const fn offset(self) -> usize {
        match self {
            Self::A => 0x000,
            Self::B => 0x040,
            Self::C => 0x200,
        }
    }
}

/// The serial ports.
#[derive(Debug)]
#[doc(alias = "uart")]
pub struct SerialPorts<R, T> {
    registers: R,
    timer: T,
}

impl<R: Registers<Uart>, T: Timer> SerialPorts<R, T> {
    pub const fn new(registers: R, timer: T) -> Self {
        Self { registers, timer }
    }

    fn read(&self, port: Port, register: Register<Uart>) -> u32 {
        self.registers.read(register.add(port.offset()))
    }

    fn write(&self, port: Port, register: Register<Uart>, value: u32) {
        self.registers.write(register.add(port.offset()), value);
    }

    fn line_status(&self, port: Port) -> LineStatus {
        LineStatus::from_bits_retain(self.read(port, LSR))
    }

    fn close_divisor_latch(&self, port: Port) {
        let control = self.read(port, LCR);
        let latch = LineControl::DIVISOR_LATCH_ACCESS.bits();
        self.write(port, LCR, control & !latch);
    }

    /// Waits for as long as `count` cycles of the sample clock take.
    fn wait_cycles(&self, baud_rate: u32, count: u32) {
        let duration = (count * 1_000_000).div_ceil(16 * baud_rate);
        self.timer.wait_us(duration);
    }

    /// Sets up a port for 8 data bits without parity. `inverted` swaps the
    /// levels of the output.
    #[doc(alias = "Initialize")]
    pub fn initialize(&self, port: Port, baud_rate: u32, inverted: bool) {
        const CLOCK_RATE: u32 = 408_000_000;
        let divisor = (CLOCK_RATE + baud_rate * 8) / (baud_rate * 16);

        self.wait_flush(port);
        self.timer.wait_us(100);

        self.close_divisor_latch(port);
        self.write(port, IER, 0);
        self.write(port, MCR, 0);

        let control = LineControl::DIVISOR_LATCH_ACCESS | LineControl::WORD_LENGTH_8;
        self.write(port, LCR, control.bits());
        self.write(port, DLL, divisor & 0xFF);
        self.write(port, DLH, divisor >> 8 & 0xFF);
        self.close_divisor_latch(port);
        self.read(port, SPR);
        // Three symbols.
        self.timer.wait_us(3_000_000u32.div_ceil(baud_rate));

        self.write(port, FCR, FifoControl::ENABLE.bits());
        let inversion = match inverted {
            true => Inversion::TRANSMIT,
            false => Inversion::empty(),
        };
        self.write(port, IRDA_CSR, inversion.bits());
        self.read(port, SPR);
        self.wait_cycles(baud_rate, 3);

        self.wait_flush(port);
        let clear = FifoControl::CLEAR_RECEIVE | FifoControl::CLEAR_TRANSMIT;
        let fifo = self.read(port, FCR);
        self.write(port, FCR, fifo | clear.bits());
        self.wait_cycles(baud_rate, 32);

        self.wait_flush(port);
        while self
            .line_status(port)
            .contains(LineStatus::RECEIVER_DATA_READY)
        {}
        self.timer.wait_us(100);
    }

    /// Sends text and puts a carriage return in front of each line feed.
    #[doc(alias = "SendText")]
    pub fn send_text(&self, port: Port, text: &[u8]) {
        for &byte in text {
            if byte == b'\n' {
                self.send_byte(port, b'\r');
            }
            self.send_byte(port, byte);
        }
    }

    fn send_byte(&self, port: Port, byte: u8) {
        while self
            .line_status(port)
            .contains(LineStatus::TRANSMIT_FIFO_FULL)
        {}
        self.registers.write(THR.add(port.offset()), byte);
    }

    /// Waits until everything is sent.
    #[doc(alias = "WaitFlush")]
    pub fn wait_flush(&self, port: Port) {
        while !self
            .line_status(port)
            .contains(LineStatus::TRANSMITTER_EMPTY)
        {}
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::{Bus, Event};

    use super::*;

    #[test]
    fn initializes_like_upstream() {
        let bus = Bus::new();
        let registers = bus.block("uart");
        registers.preset(LSR.add(0x200), 0x40);
        let uart = SerialPorts::new(registers, bus.timer());
        uart.initialize(Port::LEFT_JOY_CON, 115_200, true);
        assert_eq!(
            bus.take(),
            [
                Event::Wait(100),
                Event::Write("uart", 0x20C, 0),
                Event::Write("uart", 0x204, 0),
                Event::Write("uart", 0x210, 0),
                Event::Write("uart", 0x20C, 0x83),
                Event::Write("uart", 0x200, 221),
                Event::Write("uart", 0x204, 0),
                Event::Write("uart", 0x20C, 0x03),
                Event::Wait(27),
                Event::Write("uart", 0x208, 1),
                Event::Write("uart", 0x220, 2),
                Event::Wait(2),
                Event::Write("uart", 0x208, 7),
                Event::Wait(18),
                Event::Wait(100)
            ]
        );
    }

    #[test]
    fn sends_text() {
        let bus = Bus::new();
        let registers = bus.block("uart");
        registers.script(LSR.add(0x40), [0x100, 0x100, 0]);
        let uart = SerialPorts::new(registers, bus.timer());
        uart.send_text(Port::RIGHT_JOY_CON, b"a\n");
        assert_eq!(
            bus.take_writes(),
            [
                ("uart", 0x40, b'a'.into()),
                ("uart", 0x40, b'\r'.into()),
                ("uart", 0x40, b'\n'.into())
            ]
        );
    }
}
