// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The records of threads in the memory of a program.

use ams_results::{Result, osdbg};

use crate::{Target, ThreadKind};

/// Where a record is.
#[derive(Clone, Copy, Debug)]
pub struct Pointer {
    pub kind: ThreadKind,
    pub record: u64,
}

/// What a record says. Unknown addresses are zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    pub base_priority: Option<i32>,
    pub stack: u64,
    pub stack_size: u64,
    pub argument: u64,
    pub function: u64,
    pub name: u64,
}

/// A copy of memory of the program.
struct Bytes<const SIZE: usize>([u8; SIZE]);

impl<const SIZE: usize> Bytes<SIZE> {
    fn read(target: &impl Target, address: u64) -> Result<Self> {
        let mut bytes = [0; SIZE];
        target.read(address, &mut bytes)?;
        Ok(Self(bytes))
    }

    fn get<const N: usize>(&self, offset: usize) -> [u8; N] {
        self.0[offset..offset + N]
            .try_into()
            .expect("the size is right")
    }

    fn u16(&self, offset: usize) -> u16 {
        u16::from_le_bytes(self.get(offset))
    }

    fn u32(&self, offset: usize) -> u32 {
        u32::from_le_bytes(self.get(offset))
    }

    fn u64(&self, offset: usize) -> u64 {
        u64::from_le_bytes(self.get(offset))
    }

    fn pointer(&self, offset: usize, is_lp64: bool) -> u64 {
        match is_lp64 {
            true => self.u64(offset),
            false => self.u32(offset).into(),
        }
    }
}

/// The end of the thread-local region has the pointer to the record.
mod region {
    pub const SIZE: usize = 0x200;

    /// "!TV$" marks threads of the homebrew library.
    pub const HOMEBREW_MAGIC: u32 = 0x2154_5624;
    pub const HOMEBREW_MAGIC_OFFSET: usize = 0x1E0;
    pub const HOMEBREW_RECORD: usize = 0x1E8;

    pub const RECORD_LP64: usize = 0x1F8;
    pub const RECORD_ILP32: usize = 0x1FC;
}

/// The arguments of a new thread of the homebrew library, on its stack.
mod entry_arguments {
    pub const SIZE: usize = 0x30;
    pub const RECORD: usize = 0;
    pub const FUNCTION: usize = 8;
    pub const ARGUMENT: usize = 0x10;
}

/// The record of the homebrew library.
mod homebrew {
    pub const SIZE: usize = 0x38;
    pub const STACK: usize = 0x10;
    pub const STACK_SIZE: usize = 0x18;
}

/// The record of system modules of Atmosphere. It contains the one of the homebrew library.
mod stratosphere {
    pub const SIZE: usize = 0xD0;
    pub const MAGIC: u16 = 0xF5A5;
    pub const MAGIC_OFFSET: usize = 0x44;
    pub const BASE_PRIORITY: usize = 0x46;
    pub const VERSION: usize = 0x48;
    pub const NAME: usize = 0x70;
    pub const STACK: usize = 0x88;
    pub const STACK_SIZE: usize = 0x90;
    pub const FUNCTION: usize = 0x98;
    pub const ARGUMENT: usize = 0xB0;
    pub const HOMEBREW_RECORD: usize = 0xD0;
}

/// Finds the record of a thread.
#[doc(alias = "GetTargetThreadType")]
pub fn find(
    target: &impl Target,
    is_lp64: bool,
    thread_local_region: u64,
    argument_and_stack_pointer: impl FnOnce() -> Result<(u64, u64)>,
) -> Option<Pointer> {
    let region = Bytes::<{ region::SIZE }>::read(target, thread_local_region).ok()?;
    let is_homebrew = region.u32(region::HOMEBREW_MAGIC_OFFSET) == region::HOMEBREW_MAGIC;
    let (mut kind, mut record) = match (is_homebrew, is_lp64) {
        (true, _) => (ThreadKind::Homebrew, region.u64(region::HOMEBREW_RECORD)),
        (false, true) => (ThreadKind::Official, region.u64(region::RECORD_LP64)),
        (false, false) => (
            ThreadKind::Official,
            region.u32(region::RECORD_ILP32).into(),
        ),
    };

    if record == 0 {
        // The thread did not run yet, so its registers still have the argument. This is the record
        // for official threads, and the top of the stack for those of the homebrew library.
        let (argument, stack_pointer) = argument_and_stack_pointer().ok()?;
        (kind, record) = if !is_homebrew && argument == stack_pointer {
            let arguments = Bytes::<{ entry_arguments::SIZE }>::read(target, argument).ok()?;
            (ThreadKind::Homebrew, arguments.u64(entry_arguments::RECORD))
        } else {
            (ThreadKind::Official, argument)
        };
        if record == 0 {
            return None;
        }
    }

    if kind == ThreadKind::Homebrew {
        let outer = record.wrapping_sub(stratosphere::HOMEBREW_RECORD as u64);
        let magic = outer.wrapping_add(stratosphere::MAGIC_OFFSET as u64);
        if Bytes::<2>::read(target, magic).is_ok_and(|magic| magic.u16(0) == stratosphere::MAGIC) {
            (kind, record) = (ThreadKind::Stratosphere, outer);
        }
    }
    Some(Pointer { kind, record })
}

impl Fields {
    /// Reads a record.
    #[doc(alias = "FillWithCurrentInfo")]
    pub fn read(
        target: &impl Target,
        kind: ThreadKind,
        is_lp64: bool,
        record: u64,
    ) -> Result<Self> {
        match kind {
            ThreadKind::Official if is_lp64 => Self::official::<0x1C0>(target, record, true),
            ThreadKind::Official => Self::official::<0x100>(target, record, false),
            ThreadKind::Stratosphere => Self::stratosphere(target, record),
            ThreadKind::Homebrew => Self::homebrew(target, record),
        }
    }

    fn official<const SIZE: usize>(
        target: &impl Target,
        record: u64,
        is_lp64: bool,
    ) -> Result<Self> {
        const LOCAL_VALUES: usize = 32;
        const NAME_SIZE: usize = 32;

        let bytes = Bytes::<SIZE>::read(target, record)?;
        let (start, pointer_size) = if is_lp64 { (0x44, 8) } else { (0x24, 4) };
        let version = bytes.u16(start + 2);
        // The first version has another field in front of the thread-local values. In 32-bit
        // programs its priority has 32 bits, and the upper half is where the version is now.
        let is_first = matches!(version, 0 | 0xFFFF);
        if !is_first && version != 1 {
            return Err(osdbg::UNSUPPORTED_THREAD_VERSION);
        }
        let pointer = |index| bytes.pointer(start + 4 + index * pointer_size, is_lp64);
        let name = 7 + usize::from(is_first) + LOCAL_VALUES + NAME_SIZE / pointer_size;
        Ok(Self {
            base_priority: Some((bytes.u16(start) as i16).into()),
            stack: pointer(1),
            stack_size: pointer(2),
            argument: pointer(3),
            function: pointer(4),
            name: pointer(name),
        })
    }

    fn stratosphere(target: &impl Target, record: u64) -> Result<Self> {
        let bytes = Bytes::<{ stratosphere::SIZE }>::read(target, record)?;
        if !matches!(bytes.u16(stratosphere::VERSION), 0 | 0xFFFF) {
            return Err(osdbg::UNSUPPORTED_THREAD_VERSION);
        }
        Ok(Self {
            base_priority: Some((bytes.u16(stratosphere::BASE_PRIORITY) as i16).into()),
            stack: bytes.u64(stratosphere::STACK),
            stack_size: bytes.u64(stratosphere::STACK_SIZE),
            argument: bytes.u64(stratosphere::ARGUMENT),
            function: bytes.u64(stratosphere::FUNCTION),
            name: bytes.u64(stratosphere::NAME),
        })
    }

    fn homebrew(target: &impl Target, record: u64) -> Result<Self> {
        let bytes = Bytes::<{ homebrew::SIZE }>::read(target, record)?;
        let stack = bytes.u64(homebrew::STACK);
        let stack_size = bytes.u64(homebrew::STACK_SIZE);
        let arguments =
            Bytes::<{ entry_arguments::SIZE }>::read(target, stack.wrapping_add(stack_size));
        let (argument, function) = arguments.map_or((0, 0), |arguments| {
            (
                arguments.u64(entry_arguments::ARGUMENT),
                arguments.u64(entry_arguments::FUNCTION),
            )
        });
        Ok(Self {
            base_priority: None,
            stack,
            stack_size,
            argument,
            function,
            name: 0,
        })
    }
}
