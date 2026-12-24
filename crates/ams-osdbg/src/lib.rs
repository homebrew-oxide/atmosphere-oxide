// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What a debugger can tell about the threads of another program.
//!
//! The kernel only knows the registers of a thread. Its name, its stack and its function are in the
//! memory of the program, in a record that depends on the library that made the thread.
//! [`ThreadInfo`] finds this record from the thread-local region and reads it.
//!
//! It reads the other program through [`Target`]. [`DebuggedProcess`] is the one for a real
//! process.

#![no_std]
#![forbid(unsafe_code)]

mod record;
mod target;

use core::fmt::{self, Write};

use ams_results::{Result, osdbg};
use ams_svc::CreateProcessParameterFlag;
use ams_util::BufferWriter;

use record::{Fields, Pointer};
pub use target::DebuggedProcess;

/// The program that is debugged.
pub trait Target {
    /// Reads memory of the program.
    fn read(&self, address: u64, buffer: &mut [u8]) -> Result;

    /// Returns the first argument and the stack pointer from the registers of a thread.
    /// `is_64_bit` tells where the stack pointer is.
    fn argument_and_stack_pointer(&self, thread_id: u64, is_64_bit: bool) -> Result<(u64, u64)>;

    /// Returns the priority that a thread has in the kernel.
    fn priority(&self, thread_id: u64) -> Result<u32>;
}

/// The library that made a thread.
#[doc(alias = "ThreadTypeType")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadKind {
    /// The library of the official programs.
    #[doc(alias = "ThreadTypeType_Nintendo")]
    Official,
    /// The library of the system modules of Atmosphere.
    #[doc(alias = "ThreadTypeType_Stratosphere")]
    Stratosphere,
    /// The library of homebrew programs.
    #[doc(alias = "ThreadTypeType_Libnx")]
    Homebrew,
}

/// A thread of another program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadInfo {
    thread_id: u64,
    is_lp64: bool,
    kind: ThreadKind,
    /// The address of the record.
    record: u64,
    fields: Fields,
    current_priority: i32,
}

/// The priority of the kernel for the priority zero.
const PRIORITY_OFFSET: i32 = 28;

impl ThreadInfo {
    /// Finds the record of a thread and reads it. `flags` come with the creation of the process,
    /// the ID and the address of the thread-local region with the creation of the thread.
    #[doc(alias = "InitializeThreadInfo")]
    pub fn new(
        target: &impl Target,
        flags: CreateProcessParameterFlag,
        thread_id: u64,
        thread_local_region: u64,
    ) -> Result<Self> {
        let address_space = flags.address_space();
        let is_lp64 = address_space == CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_36
            || address_space == CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39
            || address_space == CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_42;
        let is_64_bit = flags.contains(CreateProcessParameterFlag::IS_64_BIT);
        let registers = || target.argument_and_stack_pointer(thread_id, is_64_bit);

        let Pointer { kind, record } =
            record::find(target, is_lp64, thread_local_region, registers)
                .ok_or(osdbg::CANNOT_GET_THREAD_INFO)?;
        let mut info = Self {
            thread_id,
            is_lp64,
            kind,
            record,
            fields: Fields::default(),
            current_priority: 0,
        };
        info.update(target)?;
        Ok(info)
    }

    /// Reads the record again.
    #[doc(alias = "UpdateThreadInfo")]
    pub fn update(&mut self, target: &impl Target) -> Result {
        let fields = Fields::read(target, self.kind, self.is_lp64, self.record)?;
        let priority = target.priority(self.thread_id);
        let current = priority.map(|priority| priority as i32 - PRIORITY_OFFSET);
        // Without a stored priority, the current one has to do.
        const UNKNOWN: i32 = -1;
        let base = fields.base_priority;
        self.current_priority = current.unwrap_or(base.unwrap_or(UNKNOWN));
        self.fields = Fields {
            base_priority: Some(base.unwrap_or(self.current_priority)),
            ..fields
        };
        Ok(())
    }

    pub fn kind(&self) -> ThreadKind {
        self.kind
    }

    /// Returns the priority without the one that the thread inherits while it holds a lock.
    #[doc(alias = "GetThreadPriority")]
    pub fn priority(&self) -> i32 {
        self.fields.base_priority.unwrap_or(self.current_priority)
    }

    #[doc(alias = "GetThreadCurrentPriority")]
    pub fn current_priority(&self) -> i32 {
        self.current_priority
    }

    #[doc(alias = "GetThreadStackAddress")]
    pub fn stack_address(&self) -> u64 {
        self.fields.stack
    }

    #[doc(alias = "GetThreadStackSize")]
    pub fn stack_size(&self) -> u64 {
        self.fields.stack_size
    }

    /// Returns the address of the function that the thread runs.
    #[doc(alias = "GetThreadFunction")]
    pub fn function(&self) -> u64 {
        self.fields.function
    }

    #[doc(alias = "GetThreadFunctionArgument")]
    pub fn argument(&self) -> u64 {
        self.fields.argument
    }

    /// Returns the address of the name in the memory of the program, or zero.
    #[doc(alias = "GetThreadNamePointer")]
    pub fn name_address(&self) -> u64 {
        self.fields.name
    }

    /// Reads the name of the thread. A thread without a name gets [`Self::default_name`].
    #[doc(alias = "GetThreadName")]
    pub fn name(&self, target: &impl Target) -> Result<ThreadName> {
        if self.fields.name == 0 {
            return Ok(self.default_name());
        }
        let mut name = [0; ThreadName::SIZE];
        target.read(self.fields.name, &mut name)?;
        Ok(ThreadName(name))
    }

    /// Returns a name that is made of the address of the record.
    pub fn default_name(&self) -> ThreadName {
        let mut name = [0; ThreadName::SIZE];
        let prefix = match self.kind {
            ThreadKind::Homebrew => "libnx ",
            _ => "",
        };
        // The text always fits.
        let _ = write!(
            BufferWriter::new(&mut name),
            "{prefix}Thread_{:#012x}",
            self.record
        );
        ThreadName(name)
    }
}

/// The name of a thread.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ThreadName([u8; Self::SIZE]);

impl ThreadName {
    #[doc(alias = "ThreadNameLengthMax")]
    const SIZE: usize = 32;

    /// Returns the bytes in front of the first zero. The program can put anything there.
    pub fn as_bytes(&self) -> &[u8] {
        let end = self.0.iter().position(|byte| *byte == 0);
        &self.0[..end.unwrap_or(self.0.len())]
    }
}

impl fmt::Display for ThreadName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_bytes().utf8_chunks().try_for_each(|chunk| {
            f.write_str(chunk.valid())?;
            match chunk.invalid() {
                [] => Ok(()),
                _ => f.write_char(char::REPLACEMENT_CHARACTER),
            }
        })
    }
}

impl fmt::Debug for ThreadName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{self}\"")
    }
}
