// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::{
    BreakPointType, BreakReason, DebugEvent, DebugException, ProcessExitReason, ThreadExitReason,
};

/// The details of a debug event. Addresses fit both ABIs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugInfo {
    #[doc(alias = "DebugInfoCreateProcess")]
    CreateProcess {
        program_id: u64,
        process_id: u64,
        name: [u8; 12],
        flags: u32,
        /// Since 5.0.0.
        user_exception_context_address: u64,
    },
    #[doc(alias = "DebugInfoCreateThread")]
    CreateThread { thread_id: u64, tls_address: u64 },
    #[doc(alias = "DebugInfoExitProcess")]
    ExitProcess { reason: ProcessExitReason },
    #[doc(alias = "DebugInfoExitThread")]
    ExitThread { reason: ThreadExitReason },
    #[doc(alias = "DebugInfoException")]
    Exception {
        address: u64,
        specific: SpecificException,
    },
}

/// The details of an exception in a debug event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "DebugInfoSpecificException")]
pub enum SpecificException {
    #[doc(alias = "DebugInfoUndefinedInstructionException")]
    UndefinedInstruction { instruction: u32 },
    #[doc(alias = "DebugInfoDataAbortException")]
    DataAbort { address: u64 },
    #[doc(alias = "DebugInfoAlignmentFaultException")]
    AlignmentFault { address: u64 },
    #[doc(alias = "DebugInfoBreakPointException")]
    BreakPoint { kind: BreakPointType, address: u64 },
    #[doc(alias = "DebugInfoUserBreakException")]
    UserBreak {
        reason: BreakReason,
        address: u64,
        size: u64,
    },
    #[doc(alias = "DebugInfoDebuggerBreakException")]
    DebuggerBreak { active_thread_ids: [u64; 4] },
    #[doc(alias = "DebugInfoUndefinedSystemCallException")]
    UndefinedSystemCall { id: u32 },
    /// An exception without a structure of its own.
    Other { kind: DebugException, raw: u64 },
}

impl DebugInfo {
    pub const fn kind(&self) -> DebugEvent {
        match self {
            Self::CreateProcess { .. } => DebugEvent::CREATE_PROCESS,
            Self::CreateThread { .. } => DebugEvent::CREATE_THREAD,
            Self::ExitProcess { .. } => DebugEvent::EXIT_PROCESS,
            Self::ExitThread { .. } => DebugEvent::EXIT_THREAD,
            Self::Exception { .. } => DebugEvent::EXCEPTION,
        }
    }
}

impl SpecificException {
    pub const fn kind(&self) -> DebugException {
        match *self {
            Self::UndefinedInstruction { .. } => DebugException::UNDEFINED_INSTRUCTION,
            Self::DataAbort { .. } => DebugException::DATA_ABORT,
            Self::AlignmentFault { .. } => DebugException::ALIGNMENT_FAULT,
            Self::BreakPoint { .. } => DebugException::BREAK_POINT,
            Self::UserBreak { .. } => DebugException::USER_BREAK,
            Self::DebuggerBreak { .. } => DebugException::DEBUGGER_BREAK,
            Self::UndefinedSystemCall { .. } => DebugException::UNDEFINED_SYSTEM_CALL,
            Self::Other { kind, .. } => kind,
        }
    }
}

/// Goes through the members of a C structure in order.
struct Members<T> {
    words: T,
    /// The size of a pointer in words.
    pointer: usize,
    next: usize,
}

impl<T> Members<T> {
    fn align(&mut self, words: usize) {
        self.next = self.next.next_multiple_of(words);
    }
}

impl Members<&mut [u32]> {
    fn put_u32(&mut self, value: u32) {
        self.words[self.next] = value;
        self.next += 1;
    }

    fn put_u64(&mut self, value: u64) {
        self.align(2);
        self.put_u32(value as u32);
        self.put_u32((value >> 32) as u32);
    }

    fn put_pointer(&mut self, value: u64) {
        match self.pointer {
            1 => self.put_u32(value as u32),
            _ => self.put_u64(value),
        }
    }
}

impl Members<&[u32]> {
    fn u32(&mut self) -> u32 {
        let value = self.words[self.next];
        self.next += 1;
        value
    }

    fn u64(&mut self) -> u64 {
        self.align(2);
        u64::from(self.u32()) | u64::from(self.u32()) << 32
    }

    fn pointer(&mut self) -> u64 {
        match self.pointer {
            1 => self.u32().into(),
            _ => self.u64(),
        }
    }
}

pub(crate) fn encode(info: DebugInfo, words: &mut [u32], pointer_size: usize) {
    let mut members = Members {
        words,
        pointer: pointer_size / size_of::<u32>(),
        next: 0,
    };
    match info {
        DebugInfo::CreateProcess {
            program_id,
            process_id,
            name,
            flags,
            user_exception_context_address,
        } => {
            members.put_u64(program_id);
            members.put_u64(process_id);
            for word in name.as_chunks().0 {
                members.put_u32(u32::from_le_bytes(*word));
            }
            members.put_u32(flags);
            members.put_pointer(user_exception_context_address);
        }
        DebugInfo::CreateThread {
            thread_id,
            tls_address,
        } => {
            members.put_u64(thread_id);
            members.put_pointer(tls_address);
        }
        DebugInfo::ExitProcess { reason } => members.put_u32(reason.0),
        DebugInfo::ExitThread { reason } => members.put_u32(reason.0),
        DebugInfo::Exception { address, specific } => {
            members.put_u32(specific.kind().0);
            members.put_pointer(address);
            members.align(2);
            match specific {
                SpecificException::UndefinedInstruction { instruction } => {
                    members.put_u32(instruction);
                }
                SpecificException::DataAbort { address }
                | SpecificException::AlignmentFault { address } => members.put_pointer(address),
                SpecificException::BreakPoint { kind, address } => {
                    members.put_u32(kind.0);
                    members.put_pointer(address);
                }
                SpecificException::UserBreak {
                    reason,
                    address,
                    size,
                } => {
                    members.put_u32(reason.0);
                    members.put_pointer(address);
                    members.put_pointer(size);
                }
                SpecificException::DebuggerBreak { active_thread_ids } => {
                    for id in active_thread_ids {
                        members.put_u64(id);
                    }
                }
                SpecificException::UndefinedSystemCall { id } => members.put_u32(id),
                SpecificException::Other { raw, .. } => members.put_u64(raw),
            }
        }
    }
}

pub(crate) fn decode(kind: DebugEvent, words: &[u32], pointer_size: usize) -> Option<DebugInfo> {
    let mut members = Members {
        words,
        pointer: pointer_size / size_of::<u32>(),
        next: 0,
    };
    Some(match kind {
        DebugEvent::CREATE_PROCESS => DebugInfo::CreateProcess {
            program_id: members.u64(),
            process_id: members.u64(),
            name: {
                let mut name = [0; 12];
                for word in name.as_chunks_mut().0 {
                    *word = members.u32().to_le_bytes();
                }
                name
            },
            flags: members.u32(),
            user_exception_context_address: members.pointer(),
        },
        DebugEvent::CREATE_THREAD => DebugInfo::CreateThread {
            thread_id: members.u64(),
            tls_address: members.pointer(),
        },
        DebugEvent::EXIT_PROCESS => DebugInfo::ExitProcess {
            reason: ProcessExitReason(members.u32()),
        },
        DebugEvent::EXIT_THREAD => DebugInfo::ExitThread {
            reason: ThreadExitReason(members.u32()),
        },
        DebugEvent::EXCEPTION => {
            let kind = DebugException(members.u32());
            let address = members.pointer();
            members.align(2);
            let specific = match kind {
                DebugException::UNDEFINED_INSTRUCTION => SpecificException::UndefinedInstruction {
                    instruction: members.u32(),
                },
                DebugException::DATA_ABORT => SpecificException::DataAbort {
                    address: members.pointer(),
                },
                DebugException::ALIGNMENT_FAULT => SpecificException::AlignmentFault {
                    address: members.pointer(),
                },
                DebugException::BREAK_POINT => SpecificException::BreakPoint {
                    kind: BreakPointType(members.u32()),
                    address: members.pointer(),
                },
                DebugException::USER_BREAK => SpecificException::UserBreak {
                    reason: BreakReason(members.u32()),
                    address: members.pointer(),
                    size: members.pointer(),
                },
                DebugException::DEBUGGER_BREAK => SpecificException::DebuggerBreak {
                    active_thread_ids: core::array::from_fn(|_| members.u64()),
                },
                DebugException::UNDEFINED_SYSTEM_CALL => {
                    SpecificException::UndefinedSystemCall { id: members.u32() }
                }
                _ => SpecificException::Other {
                    kind,
                    raw: members.u64(),
                },
            };
            DebugInfo::Exception { address, specific }
        }
        _ => return None,
    })
}
