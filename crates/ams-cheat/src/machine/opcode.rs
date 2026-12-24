// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The instructions of cheats.

/// The size of a value. A program can have any number from 0 to 15, but only 1, 2, 4 and 8 work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Width(u8);

impl Width {
    /// Returns the number of bytes in memory, or `None` if such values do not exist.
    pub fn bytes(self) -> Option<usize> {
        matches!(self.0, 1 | 2 | 4 | 8).then_some(usize::from(self.0))
    }

    /// Returns how far an address moves, which even works for values that do not exist.
    pub const fn increment(self) -> u64 {
        self.0 as u64
    }

    /// Cuts a value, or returns `None` if such values do not exist.
    pub const fn cut(self, value: u64) -> Option<u64> {
        match self.0 {
            1 => Some(value as u8 as u64),
            2 => Some(value as u16 as u64),
            4 => Some(value as u32 as u64),
            8 => Some(value),
            _ => None,
        }
    }
}

/// The start of an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "MemoryAccessType")]
pub enum Region {
    MainNso,
    Heap,
    Alias,
    Aslr,
    /// The offset is the whole address.
    NonRelative,
}

impl Region {
    const fn from_nibble(nibble: u8) -> Self {
        match nibble {
            1 => Self::Heap,
            2 => Self::Alias,
            3 => Self::Aslr,
            4 => Self::NonRelative,
            _ => Self::MainNso,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "ConditionalComparisonType")]
pub enum Comparison {
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
    Equal,
    NotEqual,
    /// Is never true.
    Unknown,
}

impl Comparison {
    const fn from_nibble(nibble: u8) -> Self {
        match nibble {
            1 => Self::Greater,
            2 => Self::GreaterOrEqual,
            3 => Self::Less,
            4 => Self::LessOrEqual,
            5 => Self::Equal,
            6 => Self::NotEqual,
            _ => Self::Unknown,
        }
    }

    pub const fn is_met(self, left: u64, right: u64) -> bool {
        match self {
            Self::Greater => left > right,
            Self::GreaterOrEqual => left >= right,
            Self::Less => left < right,
            Self::LessOrEqual => left <= right,
            Self::Equal => left == right,
            Self::NotEqual => left != right,
            Self::Unknown => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "RegisterArithmeticType")]
pub enum Arithmetic {
    Addition,
    Subtraction,
    Multiplication,
    LeftShift,
    RightShift,
    And,
    Or,
    /// Ignores the second operand.
    Not,
    Xor,
    /// Copies the first operand.
    None,
    FloatAddition,
    FloatSubtraction,
    FloatMultiplication,
    FloatDivision,
    /// The result is zero.
    Unknown,
}

impl Arithmetic {
    const fn from_nibble(nibble: u8) -> Self {
        match nibble {
            0 => Self::Addition,
            1 => Self::Subtraction,
            2 => Self::Multiplication,
            3 => Self::LeftShift,
            4 => Self::RightShift,
            5 => Self::And,
            6 => Self::Or,
            7 => Self::Not,
            8 => Self::Xor,
            9 => Self::None,
            10 => Self::FloatAddition,
            11 => Self::FloatSubtraction,
            12 => Self::FloatMultiplication,
            13 => Self::FloatDivision,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "SaveRestoreRegisterOpType")]
pub enum SaveOperation {
    Restore,
    Save,
    ClearSaved,
    ClearRegister,
}

impl SaveOperation {
    const fn from_nibble(nibble: u8) -> Self {
        match nibble {
            1 => Self::Save,
            2 => Self::ClearSaved,
            3 => Self::ClearRegister,
            _ => Self::Restore,
        }
    }
}

/// The parts of an address that the machine adds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address {
    pub region: Region,
    pub register: Option<usize>,
    pub second_register: Option<usize>,
    pub offset: u64,
}

impl Address {
    const fn new(region: Region, register: Option<usize>, offset: u64) -> Self {
        Self {
            region,
            register,
            second_register: None,
            offset,
        }
    }

    const fn registers(first: usize, second: Option<usize>) -> Self {
        Self {
            region: Region::NonRelative,
            register: Some(first),
            second_register: second,
            offset: 0,
        }
    }
}

/// Where a comparison or a log entry gets its value from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "CompareRegisterValueType")]
#[doc(alias = "DebugLogValueType")]
pub enum Operand {
    Memory(Address),
    Static(u64),
    Register(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "CheatVmOpcode")]
pub enum Opcode {
    StoreStatic {
        width: Width,
        address: Address,
        value: u64,
    },
    #[doc(alias = "BeginConditionalBlock")]
    IfMemory {
        width: Width,
        address: Address,
        comparison: Comparison,
        value: u64,
    },
    #[doc(alias = "EndConditionalBlock")]
    Else,
    #[doc(alias = "EndConditionalBlock")]
    EndIf,
    #[doc(alias = "ControlLoop")]
    StartLoop {
        register: usize,
        count: u32,
    },
    #[doc(alias = "ControlLoop")]
    EndLoop {
        register: usize,
    },
    LoadRegisterStatic {
        register: usize,
        value: u64,
    },
    LoadRegisterMemory {
        width: Width,
        register: usize,
        address: Address,
    },
    StoreStaticToAddress {
        width: Width,
        address: Address,
        /// The register to move to the next value.
        increment: Option<usize>,
        value: u64,
    },
    PerformArithmeticStatic {
        width: Width,
        register: usize,
        operation: Arithmetic,
        value: u32,
    },
    /// Only continues if all of the keys are held.
    #[doc(alias = "BeginKeypressConditionalBlock")]
    #[doc(alias = "BeginExtendedKeypressConditionalBlock")]
    IfKeys {
        mask: u64,
        /// Whether the block also runs again while the keys stay held.
        repeats: bool,
    },
    PerformArithmeticRegister {
        width: Width,
        target: usize,
        source: usize,
        operation: Arithmetic,
        operand: Operand,
    },
    StoreRegisterToAddress {
        width: Width,
        source: usize,
        address: Address,
        increment: Option<usize>,
    },
    #[doc(alias = "BeginRegisterConditionalBlock")]
    IfRegister {
        width: Width,
        register: usize,
        comparison: Comparison,
        operand: Operand,
    },
    SaveRestoreRegister {
        target: usize,
        source: usize,
        operation: SaveOperation,
    },
    SaveRestoreRegisterMask {
        mask: u16,
        operation: SaveOperation,
    },
    ReadWriteStaticRegister {
        register: usize,
        static_register: usize,
    },
    PauseProcess,
    ResumeProcess,
    DebugLog {
        width: Width,
        log_id: u32,
        operand: Operand,
    },
}

impl Opcode {
    pub const fn starts_block(&self) -> bool {
        matches!(
            self,
            Self::IfMemory { .. } | Self::IfRegister { .. } | Self::IfKeys { .. }
        )
    }

    /// Takes the next instruction from a program. Returns `None` if it is unknown or not complete.
    #[doc(alias = "DecodeNextOpcode")]
    pub fn decode(words: &mut impl Iterator<Item = u32>) -> Option<Self> {
        let first = words.next()?;
        // Nibble 0 is the one that selects the opcode.
        let nibble = |index: u32| (first >> (28 - 4 * index)) as u8 & 0xF;
        let register = |index| usize::from(nibble(index));
        let flag = |index| nibble(index) != 0;

        let opcode = match nibble(0) {
            // 0TMR00AA AAAAAAAA YYYYYYYY (YYYYYYYY)
            0x0 => {
                let width = Width(nibble(1));
                let offset = long_offset(first, words)?;
                Self::StoreStatic {
                    width,
                    address: Address::new(
                        Region::from_nibble(nibble(2)),
                        Some(register(3)),
                        offset,
                    ),
                    value: value(width, words)?,
                }
            }
            // 1TMCXrAA AAAAAAAA YYYYYYYY (YYYYYYYY)
            0x1 => {
                let width = Width(nibble(1));
                let offset = long_offset(first, words)?;
                Self::IfMemory {
                    width,
                    address: Address::new(
                        Region::from_nibble(nibble(2)),
                        flag(4).then_some(register(5)),
                        offset,
                    ),
                    comparison: Comparison::from_nibble(nibble(3)),
                    value: value(width, words)?,
                }
            }
            // 2X000000
            0x2 if nibble(1) == 1 => Self::Else,
            0x2 => Self::EndIf,
            // 300R0000 VVVVVVVV
            0x3 if nibble(1) == 0 => Self::StartLoop {
                register: register(3),
                count: words.next()?,
            },
            // 310R0000
            0x3 => Self::EndLoop {
                register: register(3),
            },
            // 400R0000 VVVVVVVV VVVVVVVV
            0x4 => Self::LoadRegisterStatic {
                register: register(3),
                value: double_word(words)?,
            },
            // 5TMRIrAA AAAAAAAA
            0x5 => {
                let offset = long_offset(first, words)?;
                let (region, base) = match nibble(4) {
                    1 => (Region::NonRelative, Some(register(3))),
                    2 => (Region::NonRelative, Some(register(5))),
                    3 => (Region::from_nibble(nibble(2)), Some(register(5))),
                    _ => (Region::from_nibble(nibble(2)), None),
                };
                Self::LoadRegisterMemory {
                    width: Width(nibble(1)),
                    register: register(3),
                    address: Address::new(region, base, offset),
                }
            }
            // 6T0RIor0 VVVVVVVV VVVVVVVV
            0x6 => Self::StoreStaticToAddress {
                width: Width(nibble(1)),
                address: Address::registers(register(3), flag(5).then_some(register(6))),
                increment: flag(4).then_some(register(3)),
                value: double_word(words)?,
            },
            // 7T0RC000 VVVVVVVV
            0x7 => Self::PerformArithmeticStatic {
                width: Width(nibble(1)),
                register: register(3),
                operation: Arithmetic::from_nibble(nibble(4)),
                value: words.next()?,
            },
            // 8kkkkkkk
            0x8 => Self::IfKeys {
                mask: u64::from(first & 0x0FFF_FFFF),
                repeats: true,
            },
            // 9TCRSIs0 (VVVVVVVV (VVVVVVVV))
            0x9 => {
                let width = Width(nibble(1));
                Self::PerformArithmeticRegister {
                    width,
                    target: register(3),
                    source: register(4),
                    operation: Arithmetic::from_nibble(nibble(2)),
                    operand: if flag(5) {
                        Operand::Static(value(width, words)?)
                    } else {
                        Operand::Register(register(6))
                    },
                }
            }
            // ATSRIOxa (aaaaaaaa)
            0xA => {
                let base = register(3);
                let region = Region::from_nibble(nibble(6));
                let address = match nibble(5) {
                    1 => Address::registers(base, Some(register(6))),
                    2 => Address::new(Region::NonRelative, Some(base), short_offset(first, words)?),
                    3 => Address::new(region, Some(base), 0),
                    4 => Address::new(region, None, short_offset(first, words)?),
                    5 => Address::new(region, Some(base), short_offset(first, words)?),
                    _ => Address::registers(base, None),
                };
                Self::StoreRegisterToAddress {
                    width: Width(nibble(1)),
                    source: register(2),
                    address,
                    increment: flag(4).then_some(base),
                }
            }
            0xC => match nibble(1) {
                // C0TcSX## (VVVVVVVV (VVVVVVVV))
                0x0 => {
                    let width = Width(nibble(2));
                    Self::IfRegister {
                        width,
                        register: register(4),
                        comparison: Comparison::from_nibble(nibble(3)),
                        operand: match nibble(5) {
                            4 => Operand::Static(value(width, words)?),
                            5 => Operand::Register(register(6)),
                            kind => Operand::Memory(operand_address(kind, first, words)?),
                        },
                    }
                }
                // C10D0Sx0
                0x1 => Self::SaveRestoreRegister {
                    target: register(3),
                    source: register(5),
                    operation: SaveOperation::from_nibble(nibble(6)),
                },
                // C2x0XXXX
                0x2 => Self::SaveRestoreRegisterMask {
                    mask: first as u16,
                    operation: SaveOperation::from_nibble(nibble(2)),
                },
                // C3000XXx
                0x3 => Self::ReadWriteStaticRegister {
                    register: register(7),
                    static_register: (first >> 4) as usize & 0xFF,
                },
                // C4r00000 kkkkkkkk kkkkkkkk
                0x4 => Self::IfKeys {
                    mask: double_word(words)?,
                    repeats: flag(2),
                },
                _ => return None,
            },
            0xF => match (nibble(1), nibble(2)) {
                (0xF, 0x0) => Self::PauseProcess,
                (0xF, 0x1) => Self::ResumeProcess,
                // FFFTIX## (aaaaaaaa)
                (0xF, 0xF) => Self::DebugLog {
                    width: Width(nibble(3)),
                    log_id: u32::from(nibble(4)),
                    operand: match nibble(5) {
                        4 => Operand::Register(register(6)),
                        kind => Operand::Memory(operand_address(kind, first, words)?),
                    },
                },
                _ => return None,
            },
            _ => return None,
        };
        Some(opcode)
    }
}

fn double_word(words: &mut impl Iterator<Item = u32>) -> Option<u64> {
    let high = words.next()?;
    let low = words.next()?;
    Some(u64::from(high) << 32 | u64::from(low))
}

/// Reads an immediate value. One of a width that does not exist takes a word and is zero.
#[doc(alias = "GetNextVmInt")]
fn value(width: Width, words: &mut impl Iterator<Item = u32>) -> Option<u64> {
    if width.0 == 8 {
        return double_word(words);
    }
    let word = words.next()?;
    Some(width.cut(word.into()).unwrap_or(0))
}

/// Reads an offset of 40 bits.
fn long_offset(first: u32, words: &mut impl Iterator<Item = u32>) -> Option<u64> {
    Some(u64::from(first & 0xFF) << 32 | u64::from(words.next()?))
}

/// Reads an offset of 36 bits.
fn short_offset(first: u32, words: &mut impl Iterator<Item = u32>) -> Option<u64> {
    Some(u64::from(first & 0xF) << 32 | u64::from(words.next()?))
}

/// Reads the operands in memory that comparisons and log entries have in common.
fn operand_address(kind: u8, first: u32, words: &mut impl Iterator<Item = u32>) -> Option<Address> {
    let high = first as usize >> 4 & 0xF;
    let low = first as usize & 0xF;
    let region = Region::from_nibble(high as u8);
    Some(match kind {
        0 => Address::new(region, None, short_offset(first, words)?),
        1 => Address::new(region, Some(low), 0),
        2 => Address::new(Region::NonRelative, Some(high), short_offset(first, words)?),
        3 => Address::registers(high, Some(low)),
        _ => Address::new(Region::NonRelative, None, 0),
    })
}
