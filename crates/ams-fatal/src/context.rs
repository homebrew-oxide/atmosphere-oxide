// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The state of a processor at the time of a crash.

use core::fmt;

use ams_ncm_types::{ProgramId, open_enums};
use bytemuck::{Pod, Zeroable};

/// The most callers that a context has.
#[doc(alias = "MaxStackTraceDepth")]
pub const STACK_TRACE_DEPTH_MAX: usize = 0x20;

macro_rules! registers {
    ($($register:ident = $name:literal,)+) => {
        /// A register that a context can have.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[doc(alias = "RegisterName")]
        pub enum Register {
            $($register,)+
        }

        impl Register {
            /// All registers in the order in which a context has them.
            pub const ALL: &[Self] = &[$(Self::$register,)+];
            #[doc(alias = "RegisterName_Count")]
            const COUNT: usize = Self::ALL.len();

            /// The registers up to the program counter.
            #[doc(alias = "RegisterName_GeneralPurposeCount")]
            pub const GENERAL_PURPOSE: &[Self] =
                Self::ALL.split_at(Self::Pc as usize + 1).0;

            #[doc(alias = "RegisterNameStrings")]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$register => $name,)+
                }
            }
        }
    };
}

/// What both kinds of context can do.
macro_rules! context_methods {
    ($value:ty) => {
        impl CpuContext {
            /// Sets a register and remembers that it has a value.
            #[doc(alias = "SetRegisterValue")]
            pub fn set(&mut self, register: Register, value: $value) {
                self.registers[register as usize] = value;
                self.register_set_flags |= 1 << register as u32;
            }

            /// Returns a register if it has a value.
            #[doc(alias = "HasRegisterValue")]
            pub fn get(&self, register: Register) -> Option<$value> {
                let has_value = self.register_set_flags & 1 << register as u32 != 0;
                has_value.then_some(self.registers[register as usize])
            }

            /// Returns the return addresses of the callers.
            pub fn stack_trace(&self) -> &[$value] {
                let size = self.stack_trace_size as usize;
                &self.stack_trace[..size.min(STACK_TRACE_DEPTH_MAX)]
            }
        }
    };
}

/// The state of a program with 64-bit registers.
pub mod aarch64 {
    use super::{Pod, ProgramId, STACK_TRACE_DEPTH_MAX, Zeroable};

    registers! {
        X0 = "X0",
        X1 = "X1",
        X2 = "X2",
        X3 = "X3",
        X4 = "X4",
        X5 = "X5",
        X6 = "X6",
        X7 = "X7",
        X8 = "X8",
        X9 = "X9",
        X10 = "X10",
        X11 = "X11",
        X12 = "X12",
        X13 = "X13",
        X14 = "X14",
        X15 = "X15",
        X16 = "X16",
        X17 = "X17",
        X18 = "X18",
        X19 = "X19",
        X20 = "X20",
        X21 = "X21",
        X22 = "X22",
        X23 = "X23",
        X24 = "X24",
        X25 = "X25",
        X26 = "X26",
        X27 = "X27",
        X28 = "X28",
        Fp = "FP",
        Lr = "LR",
        Sp = "SP",
        Pc = "PC",
        PState = "PState",
        Afsr0 = "Afsr0",
        Afsr1 = "Afsr1",
        Esr = "Esr",
        Far = "Far",
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
    #[repr(C)]
    pub struct CpuContext {
        /// The values in the order of [`Register`], also of those that are not set.
        pub registers: [u64; Register::COUNT],
        pub stack_trace: [u64; STACK_TRACE_DEPTH_MAX],
        /// The address of the first module of the program.
        #[doc(alias = "SetBaseAddress")]
        pub base_address: u64,
        pub register_set_flags: u64,
        pub stack_trace_size: u32,
        pub reserved: u32,
    }

    const _: () = assert!(size_of::<CpuContext>() == 0x248);

    context_methods!(u64);

    impl CpuContext {
        /// Names the program that crashed. Only Atmosphère does this, in a register that programs
        /// have no access to.
        #[doc(alias = "SetProgramIdForAtmosphere")]
        pub fn set_program_id(&mut self, program_id: ProgramId) {
            self.registers[Register::Afsr0 as usize] = program_id.0;
        }

        /// Returns the program of [`Self::set_program_id`].
        #[doc(alias = "GetProgramIdForAtmosphere")]
        pub fn program_id(&self) -> ProgramId {
            ProgramId(self.registers[Register::Afsr0 as usize])
        }
    }
}

/// The state of a program with 32-bit registers.
pub mod aarch32 {
    use super::{Pod, ProgramId, STACK_TRACE_DEPTH_MAX, Zeroable};

    registers! {
        R0 = "R0",
        R1 = "R1",
        R2 = "R2",
        R3 = "R3",
        R4 = "R4",
        R5 = "R5",
        R6 = "R6",
        R7 = "R7",
        R8 = "R8",
        R9 = "R9",
        R10 = "R10",
        Fp = "FP",
        Ip = "IP",
        Lr = "LR",
        Sp = "SP",
        Pc = "PC",
        PState = "PState",
        Afsr0 = "Afsr0",
        Afsr1 = "Afsr1",
        Esr = "Esr",
        Far = "Far",
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
    #[repr(C)]
    pub struct CpuContext {
        /// The values in the order of [`Register`], also of those that are not set.
        pub registers: [u32; Register::COUNT],
        pub stack_trace: [u32; STACK_TRACE_DEPTH_MAX],
        pub stack_trace_size: u32,
        /// The address of the first module of the program.
        #[doc(alias = "SetBaseAddress")]
        pub base_address: u32,
        pub register_set_flags: u32,
    }

    const _: () = assert!(size_of::<CpuContext>() == 0xE0);

    context_methods!(u32);

    impl CpuContext {
        /// Names the program that crashed. Only Atmosphère does this, in registers that programs
        /// have no access to.
        #[doc(alias = "SetProgramIdForAtmosphere")]
        pub fn set_program_id(&mut self, program_id: ProgramId) {
            self.registers[Register::Afsr0 as usize] = program_id.0 as u32;
            self.registers[Register::Afsr1 as usize] = (program_id.0 >> 32) as u32;
        }

        /// Returns the program of [`Self::set_program_id`].
        #[doc(alias = "GetProgramIdForAtmosphere")]
        pub fn program_id(&self) -> ProgramId {
            let low = self.registers[Register::Afsr0 as usize];
            let high = self.registers[Register::Afsr1 as usize];
            ProgramId(u64::from(high) << 32 | u64::from(low))
        }
    }
}

open_enums! {
    /// Which registers a program has.
    pub struct Architecture(u32) {
        #[doc(alias = "Architecture_Aarch64")]
        AARCH64 = 0,
        #[doc(alias = "Architecture_Aarch32")]
        AARCH32 = 1,
    }
}

/// The state of a program of either architecture. By default it is empty.
#[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct CpuContext {
    /// One of the two kinds of context, at the start.
    state: [u64; 0x49],
    pub architecture: Architecture,
    pub kind: u32,
}

const _: () = assert!(size_of::<CpuContext>() == 0x250);

impl CpuContext {
    /// Returns the state as one of a 64-bit program, whatever the architecture is.
    pub fn aarch64(&self) -> &aarch64::CpuContext {
        bytemuck::cast_ref(&self.state)
    }

    pub fn aarch64_mut(&mut self) -> &mut aarch64::CpuContext {
        bytemuck::cast_mut(&mut self.state)
    }

    /// Returns the state as one of a 32-bit program, whatever the architecture is.
    pub fn aarch32(&self) -> &aarch32::CpuContext {
        bytemuck::from_bytes(&self.bytes()[..size_of::<aarch32::CpuContext>()])
    }

    pub fn aarch32_mut(&mut self) -> &mut aarch32::CpuContext {
        let bytes = bytemuck::bytes_of_mut(&mut self.state);
        bytemuck::from_bytes_mut(&mut bytes[..size_of::<aarch32::CpuContext>()])
    }

    fn bytes(&self) -> &[u8] {
        bytemuck::bytes_of(&self.state)
    }
}

impl Default for CpuContext {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl fmt::Debug for CpuContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut context = f.debug_struct("CpuContext");
        match self.architecture {
            Architecture::AARCH32 => context.field("state", self.aarch32()),
            _ => context.field("state", self.aarch64()),
        };
        context
            .field("architecture", &self.architecture)
            .field("kind", &self.kind)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use core::mem::offset_of;

    use super::*;

    #[test]
    fn layout_is_the_one_of_upstream() {
        assert_eq!(offset_of!(aarch64::CpuContext, stack_trace), 0x130);
        assert_eq!(offset_of!(aarch64::CpuContext, base_address), 0x230);
        assert_eq!(offset_of!(aarch64::CpuContext, register_set_flags), 0x238);
        assert_eq!(offset_of!(aarch64::CpuContext, stack_trace_size), 0x240);
        assert_eq!(offset_of!(aarch32::CpuContext, stack_trace), 0x54);
        assert_eq!(offset_of!(aarch32::CpuContext, stack_trace_size), 0xD4);
        assert_eq!(offset_of!(aarch32::CpuContext, base_address), 0xD8);
        assert_eq!(offset_of!(aarch32::CpuContext, register_set_flags), 0xDC);
        assert_eq!(offset_of!(CpuContext, architecture), 0x248);
    }

    #[test]
    fn registers_have_their_places() {
        assert_eq!(aarch64::Register::GENERAL_PURPOSE.len(), 33);
        assert_eq!(aarch32::Register::GENERAL_PURPOSE.len(), 16);
        assert_eq!(aarch64::Register::Far as usize, 37);
        assert_eq!(aarch32::Register::Far as usize, 20);
        for (index, register) in aarch64::Register::ALL.iter().enumerate() {
            assert_eq!(*register as usize, index);
        }

        let mut context = CpuContext::default();
        context.aarch64_mut().set(aarch64::Register::Pc, 0x1234);
        assert_eq!(context.aarch64().get(aarch64::Register::Pc), Some(0x1234));
        assert_eq!(context.aarch64().get(aarch64::Register::Sp), None);
        assert_eq!(bytemuck::bytes_of(&context)[0x100..0x102], [0x34, 0x12]);
        assert_eq!(context.aarch64().register_set_flags, 1 << 32);
        // Both kinds use the same memory.
        assert_eq!(context.aarch32().registers[0], 0);
        context.aarch32_mut().set(aarch32::Register::R1, 7);
        assert_eq!(context.aarch64().registers[0], 7 << 32);
    }

    #[test]
    fn program_goes_through_unused_registers() {
        let program_id = ProgramId(0x0100_0000_0000_1234);
        let mut context = CpuContext::default();
        context.aarch64_mut().set_program_id(program_id);
        assert_eq!(context.aarch64().program_id(), program_id);
        assert_eq!(context.aarch64().get(aarch64::Register::Afsr0), None);
        context.aarch32_mut().set_program_id(program_id);
        assert_eq!(context.aarch32().program_id(), program_id);
        assert_eq!(context.aarch32().registers[17..19], [0x1234, 0x0100_0000]);
    }

    #[test]
    fn stack_trace_ends_at_the_end_of_the_memory() {
        let mut context = CpuContext::default();
        context.aarch64_mut().stack_trace_size = 2;
        assert_eq!(context.aarch64().stack_trace().len(), 2);
        context.aarch64_mut().stack_trace_size = u32::MAX;
        assert_eq!(context.aarch64().stack_trace().len(), STACK_TRACE_DEPTH_MAX);
    }
}
