// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What happens in the program while it runs, and what the debugger hears about it.

use ams_svc_user::lp64::DebugEventInfo;
use ams_svc_user::{
    BreakPointType, BreakReason, DebugInfo, ProcessExitReason, SpecificException, SvcId,
    ThreadContextFlag,
};

use crate::debug_registers::Access;
use crate::process::DebugProcess;
use crate::signal::Signal;
use crate::text::Text;

/// The instruction that the official software and [`DebugProcess`] use for breakpoints.
const SDK_BREAK: u32 = 0xE7FF_FFFF;
const THUMB_STATE: u32 = 0x20;

/// Whether an instruction stops the program on purpose.
fn is_break(instruction: u32) -> bool {
    const ARM_BREAK: u32 = 0xE7FF_DEFE;
    const A64_BRK: (u32, u32) = (0xFFE0_001F, 0xD420_0000);
    const A64_HLT: (u32, u32) = (0xFFE0_001F, 0xD440_0000);
    const A32_BKPT: (u32, u32) = (0xFFF0_00F0, 0xE120_0070);

    matches!(instruction, SDK_BREAK | ARM_BREAK)
        || [A64_BRK, A64_HLT, A32_BKPT]
            .iter()
            .any(|(mask, value)| instruction & mask == *value)
}

fn is_thumb_break(instruction: u32) -> bool {
    const BKPT: (u32, u32) = (0xFF00, 0xBE00);
    const SDK_BREAK: u32 = 0xB680;

    instruction & BKPT.0 == BKPT.1 || instruction & 0xFFFF == SDK_BREAK
}

/// The first instruction of a homebrew program, which a breakpoint replaces.
#[derive(Clone, Copy, Debug)]
struct EntryBreak {
    address: u64,
    original: [u8; 4],
}

/// Turns the events of one program into packets.
#[derive(Debug, Default)]
pub struct EventHandler {
    entry_break: Option<EntryBreak>,
}

/// The program continues, and the debugger does not hear about the event.
struct Continued;

impl EventHandler {
    /// Handles an event. Writes a packet if the debugger has to know it. Returns whether the
    /// program has ended.
    #[doc(alias = "ProcessDebugEvents")]
    pub fn handle(
        &mut self,
        process: &mut DebugProcess,
        event: &DebugEventInfo,
        packet: &mut Text<'_>,
    ) -> bool {
        process.clear_step();
        match event.info() {
            Some(DebugInfo::Exception { address, specific }) => {
                let stop = self.handle_exception(process, event.thread_id, address, specific);
                if let Ok(Stop {
                    signal,
                    thread_id,
                    reason,
                }) = stop
                {
                    let process_id = process.process_id();
                    let signal_number = signal as u8;
                    packet.print(format_args!(
                        "T{signal_number:02X}thread:p{process_id:x}.{thread_id:x};"
                    ));
                    match reason {
                        Reason::Other => {}
                        Reason::Software => packet.push(b"swbreak:;"),
                        Reason::Hardware => packet.push(b"hwbreak:;"),
                        Reason::Access { access, address } => {
                            let kind = match access {
                                Access {
                                    read: true,
                                    write: true,
                                } => "awatch",
                                Access { read: true, .. } => "rwatch",
                                _ => "watch",
                            };
                            packet.print(format_args!("{kind}:{address:x};"));
                        }
                    }
                    process.set_last_thread_id(thread_id);
                    process.last_signal = signal;
                }
            }
            Some(DebugInfo::ExitProcess { reason }) => {
                if reason == ProcessExitReason::EXIT_PROCESS {
                    packet.push(b"W00");
                } else {
                    packet.print(format_args!("X{:02X}", Signal::Killed as u8));
                }
                process.detach();
                return true;
            }
            _ => {
                let _ = process.resume(None);
            }
        }
        false
    }

    fn handle_exception(
        &mut self,
        process: &mut DebugProcess,
        thread_id: u64,
        address: u64,
        exception: SpecificException,
    ) -> Result<Stop, Continued> {
        let stop = |signal, reason| Stop {
            signal,
            thread_id,
            reason,
        };
        Ok(match exception {
            SpecificException::BreakPoint { kind, .. } => {
                let reason = match kind {
                    BreakPointType::HARDWARE_INSTRUCTION => Reason::Hardware,
                    _ => Reason::Access {
                        access: process.watched_access(address).unwrap_or_default(),
                        address,
                    },
                };
                stop(Signal::BreakpointTrap, reason)
            }
            SpecificException::UserBreak {
                reason,
                address: argument,
                ..
            } => {
                let is_notification = reason.0 & BreakReason::NOTIFICATION_ONLY_FLAG.0 != 0;
                if is_notification {
                    let reason = BreakReason(reason.0 & !BreakReason::NOTIFICATION_ONLY_FLAG.0);
                    self.handle_notification(process, reason, argument);
                }
                if is_notification || !is_from_break_call(process, thread_id) {
                    let _ = process.resume(None);
                    return Err(Continued);
                }
                stop(Signal::BreakpointTrap, Reason::Other)
            }
            SpecificException::DebuggerBreak { .. } => {
                let thread_id = process.thread_id_for_break();
                process.set_last_thread_id(thread_id);
                process.select_thread(thread_id);
                Stop {
                    signal: Signal::Interrupt,
                    thread_id,
                    reason: Reason::Other,
                }
            }
            SpecificException::UndefinedInstruction { instruction } => {
                let context = process.context(thread_id, ThreadContextFlag::CONTROL);
                let is_break = match context {
                    Ok(context) if context.pstate & THUMB_STATE != 0 => is_thumb_break(instruction),
                    Ok(_) => is_break(instruction),
                    Err(_) => false,
                };
                match is_break {
                    false => stop(Signal::IllegalInstruction, Reason::Other),
                    // The debugger does not know this breakpoint.
                    true if self.take_entry_break(process, address, instruction) => {
                        stop(Signal::BreakpointTrap, Reason::Other)
                    }
                    true => stop(Signal::BreakpointTrap, Reason::Software),
                }
            }
            _ => stop(Signal::SegmentationFault, Reason::Other),
        })
    }

    fn handle_notification(
        &mut self,
        process: &mut DebugProcess,
        reason: BreakReason,
        address: u64,
    ) {
        if matches!(
            reason,
            BreakReason::POST_LOAD_DLL | BreakReason::POST_UNLOAD_DLL
        ) {
            process.collect_modules();
        }

        // The homebrew loader has just loaded a program. The debugger can set breakpoints when it
        // stops at the start.
        if reason == BreakReason::POST_LOAD_DLL && process.description().is_homebrew_loader {
            let mut original = [0; 4];
            let is_set = process
                .read_memory(&mut original, address)
                .and_then(|()| process.write_memory(&SDK_BREAK.to_le_bytes(), address));
            if is_set.is_ok() {
                self.entry_break = Some(EntryBreak { address, original });
            }
        }
    }

    /// Removes the breakpoint at the start of a homebrew program if the program stopped there.
    fn take_entry_break(&mut self, process: &DebugProcess, address: u64, instruction: u32) -> bool {
        let is_here = |entry: &mut EntryBreak| {
            entry.address == address
                && instruction == SDK_BREAK
                && process.write_memory(&entry.original, address).is_ok()
        };
        self.entry_break.take_if(is_here).is_some()
    }
}

struct Stop {
    signal: Signal,
    thread_id: u64,
    reason: Reason,
}

enum Reason {
    Software,
    Hardware,
    Access { access: Access, address: u64 },
    Other,
}

/// Returns whether a thread is at the system call that breaks. Without a debugger, the program
/// would have ended there.
fn is_from_break_call(process: &DebugProcess, thread_id: u64) -> bool {
    const NUMBER: u32 = SvcId::Break as u32;
    let expected = match process.is_64_bit() {
        true => 0xD400_0001 | NUMBER << 5,
        false => 0xEF00_0000 | NUMBER,
    };
    let mut instruction = [0; 4];
    let is_read = process
        .context(thread_id, ThreadContextFlag::CONTROL)
        .and_then(|context| process.read_memory(&mut instruction, context.pc));
    is_read.is_err() || u32::from_le_bytes(instruction) == expected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breaks_are_known() {
        for instruction in [
            0xE7FF_FFFF,
            0xE7FF_DEFE,
            0xD420_0000,
            0xD43E_0000,
            0xD440_0020,
            0xE120_0070,
            0xE12F_FF7F,
        ] {
            assert!(is_break(instruction), "{instruction:08x}");
        }
        for instruction in [0, 0xD503_201F, 0xD420_0001, 0xE12F_FF1E] {
            assert!(!is_break(instruction), "{instruction:08x}");
        }
        assert!(is_thumb_break(0xBE12));
        assert!(is_thumb_break(0xB680));
        assert!(!is_thumb_break(0xBF00));
    }
}
