// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The registers of a thread with the numbers and the order that the documents for GDB describe.

use ams_svc_user::ThreadContextFlag;
use ams_svc_user::aarch64::ThreadContext;

use crate::text::{Text, decode_hex};

const FPSCR_STATUS: u32 = 0xF800_00FF;
const FPSCR_CONTROL: u32 = 0x07FF_FF00;

/// The value of a register. Its size is the one that GDB knows for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    U32(u32),
    U64(u64),
    U128(u128),
}

impl Value {
    fn size(self) -> usize {
        match self {
            Self::U32(_) => 4,
            Self::U64(_) => 8,
            Self::U128(_) => 16,
        }
    }

    /// Writes the bytes in the order of the memory. Zeros are run-length encoded.
    #[doc(alias = "SetGdbRegister32")]
    #[doc(alias = "SetGdbRegister64")]
    #[doc(alias = "SetGdbRegister128")]
    fn write(self, text: &mut Text<'_>) {
        match self {
            Self::U32(0) => text.push(b"0*\"00"),
            Self::U64(0) => text.push(b"0*,"),
            Self::U128(0) => text.push(b"0*<"),
            Self::U32(value) => text.push_hex(&value.to_le_bytes()),
            Self::U64(value) => text.push_hex(&value.to_le_bytes()),
            Self::U128(value) => text.push_hex(&value.to_le_bytes()),
        }
    }

    /// Returns the value of the same size at the start of a text.
    #[doc(alias = "ParseGdbRegister")]
    fn parse(self, text: &[u8]) -> Option<Self> {
        let mut bytes = [0; 16];
        let size = self.size();
        if !decode_hex(text, &mut bytes[..size]) {
            return None;
        }
        let value = u128::from_le_bytes(bytes);
        Some(match self {
            Self::U32(_) => Self::U32(value as u32),
            Self::U64(_) => Self::U64(value as u64),
            Self::U128(_) => Self::U128(value),
        })
    }

    fn bits(self) -> u128 {
        match self {
            Self::U32(value) => value.into(),
            Self::U64(value) => value.into(),
            Self::U128(value) => value,
        }
    }
}

/// A register by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Register {
    General(usize),
    FramePointer,
    Link,
    StackPointer,
    ProgramCounter,
    Status,
    Vector(usize),
    /// Half of a vector register, for 32-bit programs.
    Double(usize),
    FloatStatus,
    FloatControl,
    /// Status and control in one register, for 32-bit programs.
    FloatStatusAndControl,
}

impl Register {
    /// Finds a register by its number in the documents.
    pub fn from_number(number: u64, is_64_bit: bool) -> Option<Self> {
        let number = usize::try_from(number).ok()?;
        Some(match (number, is_64_bit) {
            (0..=28, true) | (0..=14, false) => Self::General(number),
            (29, true) => Self::FramePointer,
            (30, true) => Self::Link,
            (31, true) => Self::StackPointer,
            (32, true) | (15, false) => Self::ProgramCounter,
            (33, true) | (25, false) => Self::Status,
            (34..=65, true) => Self::Vector(number - 34),
            (66, true) => Self::FloatStatus,
            (67, true) => Self::FloatControl,
            (26..=57, false) => Self::Double(number - 26),
            (58, false) => Self::FloatStatusAndControl,
            _ => return None,
        })
    }

    /// Returns the registers in a packet with all of them.
    fn all(is_64_bit: bool) -> impl Iterator<Item = Self> {
        // The vector registers of 32-bit programs are whole there.
        let (numbers, vectors, last): (_, _, &[Self]) = match is_64_bit {
            true => (0..34, 32, &[Self::FloatStatus, Self::FloatControl]),
            false => (0..26, 16, &[Self::FloatStatusAndControl]),
        };
        numbers
            .filter_map(move |number| Self::from_number(number, is_64_bit))
            .chain((0..vectors).map(Self::Vector))
            .chain(last.iter().copied())
    }

    /// Returns the groups that a debugger has to read or write for the register.
    #[doc(alias = "RegisterToContextFlags")]
    pub fn groups(self, is_64_bit: bool) -> ThreadContextFlag {
        match self {
            // The kernel counts these two as control registers, but only in 32-bit programs.
            Self::General(13 | 14) if !is_64_bit => ThreadContextFlag::CONTROL,
            Self::General(_) => ThreadContextFlag::GENERAL,
            Self::FramePointer
            | Self::Link
            | Self::StackPointer
            | Self::ProgramCounter
            | Self::Status => ThreadContextFlag::CONTROL,
            Self::Vector(_) | Self::Double(_) => ThreadContextFlag::FPU,
            Self::FloatStatus | Self::FloatControl | Self::FloatStatusAndControl => {
                ThreadContextFlag::FPU_CONTROL
            }
        }
    }

    fn get(self, context: &ThreadContext, is_64_bit: bool) -> Value {
        let word = |value: u64| match is_64_bit {
            true => Value::U64(value),
            false => Value::U32(value as u32),
        };
        match self {
            Self::General(index) => word(context.r[index]),
            Self::FramePointer => word(context.fp),
            Self::Link => word(context.lr),
            Self::StackPointer => word(context.sp),
            Self::ProgramCounter => word(context.pc),
            Self::Status => Value::U32(context.pstate),
            Self::Vector(index) => Value::U128(context.v[index]),
            Self::Double(index) => Value::U64((context.v[index / 2] >> (64 * (index % 2))) as u64),
            Self::FloatStatus => Value::U32(context.fpsr),
            Self::FloatControl => Value::U32(context.fpcr),
            Self::FloatStatusAndControl => {
                Value::U32(context.fpsr & FPSCR_STATUS | context.fpcr & FPSCR_CONTROL)
            }
        }
    }

    fn set(self, context: &mut ThreadContext, value: Value) {
        let bits = value.bits();
        match self {
            Self::General(index) => context.r[index] = bits as u64,
            Self::FramePointer => context.fp = bits as u64,
            Self::Link => context.lr = bits as u64,
            Self::StackPointer => context.sp = bits as u64,
            Self::ProgramCounter => context.pc = bits as u64,
            Self::Status => context.pstate = bits as u32,
            Self::Vector(index) => context.v[index] = bits,
            Self::Double(index) => {
                let shift = 64 * (index % 2);
                let vector = &mut context.v[index / 2];
                *vector = *vector & !(u128::from(u64::MAX) << shift) | bits << shift;
            }
            Self::FloatStatus => context.fpsr = bits as u32,
            Self::FloatControl => context.fpcr = bits as u32,
            Self::FloatStatusAndControl => {
                context.fpsr = bits as u32 & FPSCR_STATUS;
                context.fpcr = bits as u32 & FPSCR_CONTROL;
            }
        }
    }

    #[doc(alias = "SetGdbRegisterPacket")]
    pub fn write(self, context: &ThreadContext, is_64_bit: bool, text: &mut Text<'_>) {
        self.get(context, is_64_bit).write(text);
    }

    /// Changes the register to the value in a text. Returns false if there is none.
    #[doc(alias = "ParseGdbRegisterPacket")]
    pub fn parse(self, context: &mut ThreadContext, is_64_bit: bool, text: &[u8]) -> bool {
        let value = self.get(context, is_64_bit).parse(text);
        value.map(|value| self.set(context, value)).is_some()
    }
}

/// Writes all registers.
#[doc(alias = "SetGdbRegisterPacket")]
pub fn write_all(context: &ThreadContext, is_64_bit: bool, text: &mut Text<'_>) {
    for register in Register::all(is_64_bit) {
        register.write(context, is_64_bit, text);
    }
}

/// Changes registers to the values in a text, which can end early.
#[doc(alias = "ParseGdbRegisterPacket")]
pub fn parse_all(context: &mut ThreadContext, is_64_bit: bool, mut text: &[u8]) {
    for register in Register::all(is_64_bit) {
        if !register.parse(context, is_64_bit, text) {
            return;
        }
        text = &text[2 * register.get(context, is_64_bit).size()..];
    }
}

/// Writes the registers that GDB needs most, each with its number.
pub fn write_important(context: &ThreadContext, is_64_bit: bool, text: &mut Text<'_>) {
    let numbers = match is_64_bit {
        true => [29, 31, 32],
        false => [11, 13, 15],
    };
    for number in numbers {
        if let Some(register) = Register::from_number(number, is_64_bit) {
            text.print(format_args!("{number:02x}:"));
            register.write(context, is_64_bit, text);
            text.push(b";");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> ThreadContext {
        let mut context = ThreadContext {
            fp: 0x1D1D,
            lr: 0x1E1E,
            sp: 0,
            pc: 0x1234_5678_9ABC,
            pstate: 0x6000_0000,
            fpsr: 0x0800_0001,
            fpcr: 0x0100_0000,
            ..ThreadContext::default()
        };
        for (index, value) in context.r.iter_mut().enumerate() {
            *value = index as u64;
        }
        for (index, value) in context.v.iter_mut().enumerate() {
            *value = (index as u128) << 100 | index as u128;
        }
        context
    }

    fn text(write: impl FnOnce(&mut Text<'_>)) -> std::string::String {
        let mut buffer = [0; 0x1000];
        let mut text = Text::new(&mut buffer);
        write(&mut text);
        std::string::String::from_utf8(text.as_bytes().to_vec()).unwrap()
    }

    #[test]
    fn values_are_in_memory_order_and_zeros_are_short() {
        let write = |number, is_64_bit| {
            let register = Register::from_number(number, is_64_bit).unwrap();
            text(|text| register.write(&context(), is_64_bit, text))
        };
        assert_eq!(write(1, true), "0100000000000000");
        assert_eq!(write(0, true), "0*,");
        assert_eq!(write(32, true), "bc9a785634120000");
        assert_eq!(write(33, true), "00000060");
        assert_eq!(write(34, true), "0*<");
        assert_eq!(write(35, true), "01000000000000000000000010000000");
        assert_eq!(write(67, true), "00000001");
        assert_eq!(write(0, false), "0*\"00");
        assert_eq!(write(15, false), "bc9a7856");
        assert_eq!(write(29, false), "0000000010000000");
        assert_eq!(write(58, false), "01000009");
        assert_eq!(Register::from_number(68, true), None);
        assert_eq!(Register::from_number(16, false), None);
        assert_eq!(Register::from_number(59, false), None);
    }

    /// Undoes the run-length encoding.
    fn expand(text: &str) -> std::vec::Vec<u8> {
        let mut result = std::vec::Vec::new();
        let mut bytes = text.bytes();
        while let Some(byte) = bytes.next() {
            match byte {
                b'*' => {
                    let count = bytes.next().unwrap() - 29;
                    let last = *result.last().unwrap();
                    result.extend(std::iter::repeat_n(last, count.into()));
                }
                _ => result.push(byte),
            }
        }
        result
    }

    #[test]
    fn all_registers_survive_the_way_there_and_back() {
        for (is_64_bit, size) in [
            (true, 34 * 8 - 4 + 32 * 16 + 8),
            (false, 17 * 4 + 16 * 16 + 4),
        ] {
            let all = expand(&text(|text| write_all(&context(), is_64_bit, text)));
            assert_eq!(all.len(), 2 * size);
            let mut parsed = ThreadContext::default();
            parse_all(&mut parsed, is_64_bit, &all);
            let again = expand(&text(|text| write_all(&parsed, is_64_bit, text)));
            assert_eq!(all, again);
            if is_64_bit {
                assert_eq!(parsed, context());
            }

            // The registers after the end keep their values.
            let mut parsed = context();
            parse_all(&mut parsed, is_64_bit, b"ff0000000000000001");
            let expected = if is_64_bit { [0xFF, 1] } else { [0xFF, 0] };
            assert_eq!(parsed.r[..2], expected);
            assert_eq!(parsed.r[2..], context().r[2..]);
        }
    }

    #[test]
    fn halves_of_vectors_change_alone() {
        let mut parsed = context();
        let register = Register::from_number(29, false).unwrap();
        assert!(register.parse(&mut parsed, false, b"0123456789abcdef"));
        assert_eq!(parsed.v[1], 0xEFCD_AB89_6745_2301_0000_0000_0000_0001);
        assert!(!register.parse(&mut parsed, false, b"0123"));
    }

    #[test]
    fn important_registers_have_numbers() {
        let important = |is_64_bit| text(|text| write_important(&context(), is_64_bit, text));
        assert_eq!(
            important(true),
            "1d:1d1d000000000000;1f:0*,;20:bc9a785634120000;"
        );
        assert_eq!(important(false), "0b:0b000000;0d:0d000000;0f:bc9a7856;");
    }
}
