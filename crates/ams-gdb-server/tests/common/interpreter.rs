// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs a few instructions of 64-bit programs, with everything that stops a program under a
//! debugger.

use std::collections::BTreeSet;

use ams_svc_user::simulation::{DebugRegisters, OtherProcess, Program};
use ams_svc_user::{BreakPointType, BreakReason, ProcessExitReason, SpecificException};

/// The number of instructions that a program without an end runs at once.
const MAX_INSTRUCTIONS: usize = 1000;

const ZERO_FLAG: u32 = 1 << 30;

pub struct Interpreter {
    /// The threads that a debugger stopped in a system call.
    in_system_call: BTreeSet<u64>,
}

impl Interpreter {
    pub fn new() -> Self {
        Self {
            in_system_call: BTreeSet::new(),
        }
    }
}

impl Program for Interpreter {
    fn run(&mut self, process: &mut OtherProcess, registers: &DebugRegisters) {
        for _ in 0..MAX_INSTRUCTIONS {
            for index in 0..process.threads.len() {
                if process.threads[index].is_suspended() {
                    continue;
                }
                let id = process.threads[index].id;
                if self.step(process, registers, id).is_none() {
                    return;
                }
            }
        }
    }
}

impl Interpreter {
    /// Runs one instruction. Returns `None` if the program stopped.
    fn step(
        &mut self,
        process: &mut OtherProcess,
        registers: &DebugRegisters,
        id: u64,
    ) -> Option<()> {
        let process_id = process.id;
        let thread = process.thread(id)?;
        let core = thread.core;
        let pc = thread.context.pc;
        let is_single_step = std::mem::take(&mut thread.is_single_step);

        if registers.breaks_at(core, process_id, pc) {
            raise(process, id, pc, instruction_break());
            return None;
        }

        let instruction = u32::from_le_bytes(*process.bytes(pc)?.first_chunk()?);
        let bits = |low: u32, count: u32| instruction >> low & ((1 << count) - 1);
        let [rd, rn] = [bits(0, 5), bits(5, 5)].map(|register| register as usize);
        let mut next = pc + 4;
        let context = &mut process.thread(id)?.context;
        match instruction {
            0xD503_201F => {}
            // movz x
            _ if instruction & 0xFF80_0000 == 0xD280_0000 => {
                context.r[rd] = u64::from(bits(5, 16)) << (16 * bits(21, 2));
            }
            // movk x
            _ if instruction & 0xFF80_0000 == 0xF280_0000 => {
                let shift = 16 * bits(21, 2);
                context.r[rd] &= !(0xFFFF << shift);
                context.r[rd] |= u64::from(bits(5, 16)) << shift;
            }
            // add x, x, #
            _ if instruction & 0xFFC0_0000 == 0x9100_0000 => {
                context.r[rd] = context.r[rn].wrapping_add(bits(10, 12).into());
            }
            // cmp x, #
            _ if instruction & 0xFFC0_001F == 0xF100_001F => {
                let is_equal = context.r[rn] == bits(10, 12).into();
                context.pstate &= !ZERO_FLAG;
                context.pstate |= if is_equal { ZERO_FLAG } else { 0 };
            }
            // str and ldr x, [x, #]
            _ if instruction & 0xFF80_0000 == 0xF900_0000 => {
                let is_load = bits(22, 1) != 0;
                let address = context.r[rn] + 8 * u64::from(bits(10, 12));
                let value = context.r[rd].to_le_bytes();
                if registers.watches(core, process_id, address..address + 8, !is_load) {
                    let kind = BreakPointType::HARDWARE_DATA;
                    let exception = SpecificException::BreakPoint { kind, address: 0 };
                    raise(process, id, address, exception);
                    return None;
                }
                let Some(memory) = process.bytes(address) else {
                    let exception = SpecificException::DataAbort { address };
                    raise(process, id, pc, exception);
                    return None;
                };
                let memory = memory.first_chunk_mut::<8>()?;
                if is_load {
                    let value = u64::from_le_bytes(*memory);
                    process.thread(id)?.context.r[rd] = value;
                } else {
                    *memory = value;
                }
            }
            // b and bl
            _ if instruction & 0x7C00_0000 == 0x1400_0000 => {
                if bits(31, 1) != 0 {
                    context.lr = next;
                }
                next = pc.wrapping_add_signed(i64::from((instruction << 6) as i32 >> 6) * 4);
            }
            // b.eq and b.ne
            _ if instruction & 0xFF00_001E == 0x5400_0000 => {
                let is_equal = context.pstate & ZERO_FLAG != 0;
                if is_equal != (bits(0, 1) != 0) {
                    let offset = (instruction << 8) as i32 >> 13;
                    next = pc.wrapping_add_signed(i64::from(offset) * 4);
                }
            }
            // ret
            0xD65F_03C0 => next = context.lr,
            // svc ExitProcess
            0xD400_00E1 => {
                process.exit(ProcessExitReason::EXIT_PROCESS);
                return None;
            }
            // svc Break
            0xD400_04C1 => {
                if !self.in_system_call.remove(&id) {
                    self.in_system_call.insert(id);
                    let exception = SpecificException::UserBreak {
                        reason: BreakReason(context.r[0] as u32),
                        address: context.r[1],
                        size: context.r[2],
                    };
                    raise(process, id, pc, exception);
                    return None;
                }
            }
            _ => {
                let exception = SpecificException::UndefinedInstruction { instruction };
                raise(process, id, pc, exception);
                return None;
            }
        }
        process.thread(id)?.context.pc = next;
        if is_single_step {
            raise(process, id, next, instruction_break());
            return None;
        }
        Some(())
    }
}

fn instruction_break() -> SpecificException {
    SpecificException::BreakPoint {
        kind: BreakPointType::HARDWARE_INSTRUCTION,
        address: 0,
    }
}

/// Reports an exception. Without a debugger, it ends the process.
fn raise(process: &mut OtherProcess, id: u64, address: u64, exception: SpecificException) {
    if !process.raise(id, address, exception) {
        process.exit(ProcessExitReason::EXCEPTION);
    }
}
