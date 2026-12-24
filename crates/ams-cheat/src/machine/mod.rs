// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The machine that runs cheats.

mod opcode;

use ams_dmnt::{CheatEntry, CheatProcessMetadata};
use ams_results::Result;
use ams_results::dmnt::cheat::VIRTUAL_MACHINE_INVALID_CONDITION_DEPTH;

use opcode::{Address, Arithmetic, Opcode, Operand, Region, SaveOperation, Width};

/// The most opcodes of all enabled cheats together.
#[doc(alias = "MaximumProgramOpcodeCount")]
pub const MAX_PROGRAM_SIZE: usize = 0x400;
#[doc(alias = "NumRegisters")]
const REGISTERS: usize = 0x10;
/// The first static registers that cheats read. They write the others.
#[doc(alias = "NumReadableStaticRegisters")]
pub const READABLE_STATIC_REGISTERS: usize = 0x80;
#[doc(alias = "NumStaticRegisters")]
pub const STATIC_REGISTERS: usize = READABLE_STATIC_REGISTERS + 0x80;

/// What a cheat can reach outside of the machine.
pub trait Environment {
    fn read(&mut self, address: u64, buffer: &mut [u8]) -> Result;
    fn write(&mut self, address: u64, data: &[u8]) -> Result;

    /// Stops the application until [`Self::resume`].
    fn pause(&mut self);
    fn resume(&mut self);

    /// Appends a value to the log file with this ID.
    fn log(&mut self, log_id: u32, value: u64);
}

/// Runs the programs of all enabled cheats one after another.
#[derive(Clone, Debug)]
#[doc(alias = "CheatVirtualMachine")]
pub struct Machine {
    program: [u32; MAX_PROGRAM_SIZE],
    program_size: usize,
    position: usize,
    condition_depth: usize,
    registers: [u64; REGISTERS],
    saved_values: [u64; REGISTERS],
    loop_starts: [usize; REGISTERS],
    static_registers: [u64; STATIC_REGISTERS],
    /// The keys of the previous run.
    previous_keys: u64,
}

impl Machine {
    pub const fn new() -> Self {
        Self {
            program: [0; MAX_PROGRAM_SIZE],
            program_size: 0,
            position: 0,
            condition_depth: 0,
            registers: [0; REGISTERS],
            saved_values: [0; REGISTERS],
            loop_starts: [0; REGISTERS],
            static_registers: [0; STATIC_REGISTERS],
            previous_keys: 0,
        }
    }

    #[doc(alias = "GetProgramSize")]
    pub const fn program_size(&self) -> usize {
        self.program_size
    }

    /// Joins the programs of the enabled cheats. Returns false, and has no program, if they are too
    /// long together.
    #[doc(alias = "LoadProgram")]
    pub fn load(&mut self, cheats: &[CheatEntry]) -> bool {
        self.program_size = 0;
        for cheat in cheats.iter().filter(|cheat| cheat.is_enabled()) {
            let opcodes = cheat.definition.program();
            let end = self.program_size + opcodes.len();
            let Some(target) = self.program.get_mut(self.program_size..end) else {
                self.program_size = 0;
                return false;
            };
            target.copy_from_slice(opcodes);
            self.program_size = end;
        }
        true
    }

    /// Returns a register that keeps its value between runs. The index must be below
    /// [`STATIC_REGISTERS`].
    #[doc(alias = "GetStaticRegister")]
    pub const fn static_register(&self, index: usize) -> u64 {
        self.static_registers[index]
    }

    pub const fn set_static_register(&mut self, index: usize, value: u64) {
        self.static_registers[index] = value;
    }

    pub const fn reset_static_registers(&mut self) {
        self.static_registers = [0; STATIC_REGISTERS];
    }

    /// Runs the program once. It ends early at an instruction that is unknown or not complete.
    ///
    /// Fails if there is an `else` without a condition.
    #[doc(alias = "Execute")]
    pub fn run(
        &mut self,
        metadata: &CheatProcessMetadata,
        keys_held: u64,
        environment: &mut impl Environment,
    ) -> Result {
        self.registers = [0; REGISTERS];
        self.saved_values = [0; REGISTERS];
        self.loop_starts = [0; REGISTERS];
        self.position = 0;
        self.condition_depth = 0;

        while let Some(opcode) = self.next() {
            if opcode.starts_block() {
                self.condition_depth += 1;
            }
            self.execute(&opcode, metadata, keys_held, environment)?;
        }
        self.previous_keys = keys_held;
        Ok(())
    }

    fn next(&mut self) -> Option<Opcode> {
        let mut words = self.program[self.position..self.program_size]
            .iter()
            .copied();
        let opcode = Opcode::decode(&mut words);
        self.position = match opcode {
            Some(_) => self.program_size - words.len(),
            // Nothing after a mistake runs.
            None => self.program_size,
        };
        opcode
    }

    fn execute(
        &mut self,
        opcode: &Opcode,
        metadata: &CheatProcessMetadata,
        keys_held: u64,
        environment: &mut impl Environment,
    ) -> Result {
        match *opcode {
            Opcode::StoreStatic {
                width,
                address,
                value,
            } => {
                let address = self.address(&address, metadata);
                write(environment, address, value, width);
            }
            Opcode::IfMemory {
                width,
                address,
                comparison,
                value,
            } => {
                let address = self.address(&address, metadata);
                let found = read(environment, address, 0, width);
                if !comparison.is_met(found, value) {
                    self.skip_block(true)?;
                }
            }
            Opcode::Else => self.skip_block(false)?,
            // An end without a condition does nothing.
            Opcode::EndIf => self.condition_depth = self.condition_depth.saturating_sub(1),
            Opcode::StartLoop { register, count } => {
                self.registers[register] = count.into();
                self.loop_starts[register] = self.position;
            }
            Opcode::EndLoop { register } => {
                self.registers[register] = self.registers[register].wrapping_sub(1);
                if self.registers[register] != 0 {
                    self.position = self.loop_starts[register];
                }
            }
            Opcode::LoadRegisterStatic { register, value } => self.registers[register] = value,
            Opcode::LoadRegisterMemory {
                width,
                register,
                address,
            } => {
                let address = self.address(&address, metadata);
                self.registers[register] =
                    read(environment, address, self.registers[register], width);
            }
            Opcode::StoreStaticToAddress {
                width,
                address,
                increment,
                value,
            } => {
                let address = self.address(&address, metadata);
                write(environment, address, value, width);
                self.increment(increment, width);
            }
            Opcode::PerformArithmeticStatic {
                width,
                register,
                operation,
                value,
            } => {
                let old = self.registers[register];
                let new = match operation {
                    Arithmetic::Addition
                    | Arithmetic::Subtraction
                    | Arithmetic::Multiplication
                    | Arithmetic::LeftShift
                    | Arithmetic::RightShift => calculate(operation, width, old, value.into()),
                    // This instruction is from a time before the other operations.
                    _ => old,
                };
                self.registers[register] = width.cut(new).unwrap_or(new);
            }
            Opcode::IfKeys { mask, repeats } => {
                let are_held = |keys: u64| keys & mask == mask;
                if !are_held(keys_held) || !repeats && are_held(self.previous_keys) {
                    self.skip_block(true)?;
                }
            }
            Opcode::PerformArithmeticRegister {
                width,
                target,
                source,
                operation,
                operand,
            } => {
                let first = self.registers[source];
                let second = match operand {
                    Operand::Register(register) => self.registers[register],
                    Operand::Static(value) => value,
                    Operand::Memory(_) => 0,
                };
                let result = calculate(operation, width, first, second);
                self.registers[target] = width.cut(result).unwrap_or(result);
            }
            Opcode::StoreRegisterToAddress {
                width,
                source,
                address,
                increment,
            } => {
                let address = self.address(&address, metadata);
                write(environment, address, self.registers[source], width);
                self.increment(increment, width);
            }
            Opcode::IfRegister {
                width,
                register,
                comparison,
                operand,
            } => {
                let left = width.cut(self.registers[register]).unwrap_or(0);
                let right = self.operand(&operand, width, metadata, environment);
                if !comparison.is_met(left, right) {
                    self.skip_block(true)?;
                }
            }
            Opcode::SaveRestoreRegister {
                target,
                source,
                operation,
            } => self.save_or_restore(operation, target, source),
            Opcode::SaveRestoreRegisterMask { mask, operation } => {
                for register in (0..REGISTERS).filter(|register| mask & 1 << register != 0) {
                    self.save_or_restore(operation, register, register);
                }
            }
            Opcode::ReadWriteStaticRegister {
                register,
                static_register,
            } => {
                if static_register < READABLE_STATIC_REGISTERS {
                    self.registers[register] = self.static_registers[static_register];
                } else {
                    self.static_registers[static_register] = self.registers[register];
                }
            }
            Opcode::PauseProcess => environment.pause(),
            Opcode::ResumeProcess => environment.resume(),
            Opcode::DebugLog {
                width,
                log_id,
                operand,
            } => {
                let value = self.operand(&operand, width, metadata, environment);
                environment.log(log_id, value);
            }
        }
        Ok(())
    }

    /// Continues after the end of the current block, or after its `else` if that can run.
    #[doc(alias = "SkipConditionalBlock")]
    fn skip_block(&mut self, stops_at_else: bool) -> Result {
        let outer_depth = self
            .condition_depth
            .checked_sub(1)
            .ok_or(VIRTUAL_MACHINE_INVALID_CONDITION_DEPTH)?;
        while self.condition_depth > outer_depth
            && let Some(opcode) = self.next()
        {
            match opcode {
                Opcode::EndIf => self.condition_depth -= 1,
                Opcode::Else if stops_at_else && self.condition_depth - 1 == outer_depth => break,
                _ if opcode.starts_block() => self.condition_depth += 1,
                _ => (),
            }
        }
        Ok(())
    }

    #[doc(alias = "GetCheatProcessAddress")]
    fn address(&self, address: &Address, metadata: &CheatProcessMetadata) -> u64 {
        let base = match address.region {
            Region::MainNso => metadata.main_nso_extents.base,
            Region::Heap => metadata.heap_extents.base,
            Region::Alias => metadata.alias_extents.base,
            Region::Aslr => metadata.aslr_extents.base,
            Region::NonRelative => 0,
        };
        [address.register, address.second_register]
            .into_iter()
            .flatten()
            .fold(base.wrapping_add(address.offset), |sum, register| {
                sum.wrapping_add(self.registers[register])
            })
    }

    fn operand(
        &self,
        operand: &Operand,
        width: Width,
        metadata: &CheatProcessMetadata,
        environment: &mut impl Environment,
    ) -> u64 {
        match operand {
            Operand::Memory(address) => {
                read(environment, self.address(address, metadata), 0, width)
            }
            Operand::Static(value) => *value,
            Operand::Register(register) => width.cut(self.registers[*register]).unwrap_or(0),
        }
    }

    fn increment(&mut self, register: Option<usize>, width: Width) {
        if let Some(register) = register {
            self.registers[register] = self.registers[register].wrapping_add(width.increment());
        }
    }

    fn save_or_restore(&mut self, operation: SaveOperation, target: usize, source: usize) {
        match operation {
            SaveOperation::Restore => self.registers[target] = self.saved_values[source],
            SaveOperation::Save => self.saved_values[target] = self.registers[source],
            SaveOperation::ClearSaved => self.saved_values[target] = 0,
            SaveOperation::ClearRegister => self.registers[target] = 0,
        }
    }
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

/// Replaces the low bytes of a value with those from memory, or none if that fails.
fn read(environment: &mut impl Environment, address: u64, old: u64, width: Width) -> u64 {
    let mut bytes = old.to_le_bytes();
    match width.bytes() {
        Some(size) if environment.read(address, &mut bytes[..size]).is_ok() => {
            u64::from_le_bytes(bytes)
        }
        _ => old,
    }
}

/// Writes the low bytes of a value. Cheats do not notice if that fails.
fn write(environment: &mut impl Environment, address: u64, value: u64, width: Width) {
    if let Some(size) = width.bytes() {
        let _ = environment.write(address, &value.to_le_bytes()[..size]);
    }
}

fn calculate(operation: Arithmetic, width: Width, first: u64, second: u64) -> u64 {
    let float = |single: fn(f32, f32) -> f32, double: fn(f64, f64) -> f64| match width.bytes() {
        Some(4) => single(f32::from_bits(first as u32), f32::from_bits(second as u32))
            .to_bits()
            .into(),
        Some(8) => double(f64::from_bits(first), f64::from_bits(second)).to_bits(),
        _ => 0,
    };
    match operation {
        Arithmetic::Addition => first.wrapping_add(second),
        Arithmetic::Subtraction => first.wrapping_sub(second),
        Arithmetic::Multiplication => first.wrapping_mul(second),
        // The processor only looks at the low bits of the distance.
        Arithmetic::LeftShift => first.wrapping_shl(second as u32),
        Arithmetic::RightShift => first.wrapping_shr(second as u32),
        Arithmetic::And => first & second,
        Arithmetic::Or => first | second,
        Arithmetic::Not => !first,
        Arithmetic::Xor => first ^ second,
        Arithmetic::None => first,
        Arithmetic::FloatAddition => float(|a, b| a + b, |a, b| a + b),
        Arithmetic::FloatSubtraction => float(|a, b| a - b, |a, b| a - b),
        Arithmetic::FloatMultiplication => float(|a, b| a * b, |a, b| a * b),
        Arithmetic::FloatDivision => float(|a, b| a / b, |a, b| a / b),
        Arithmetic::Unknown => 0,
    }
}
