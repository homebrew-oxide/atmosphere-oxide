// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_ncm_types::ProgramId;
use ams_results::{Result, ldr};

/// Arguments must be smaller than this.
#[doc(alias = "ArgumentBufferSize")]
pub const BUFFER_SIZE: usize = 0x8000;

#[doc(alias = "ArgumentMapCount")]
const COUNT: usize = 10;

struct Entry {
    /// Invalid if the entry is free.
    program_id: ProgramId,
    size: usize,
    arguments: [u8; BUFFER_SIZE],
}

impl Entry {
    fn arguments(&self) -> &[u8] {
        &self.arguments[..self.size]
    }

    fn set(&mut self, program_id: ProgramId, arguments: &[u8]) {
        self.program_id = program_id;
        self.size = arguments.len();
        self.arguments[..arguments.len()].copy_from_slice(arguments);
    }
}

/// The arguments for programs that start later. They stay until they are flushed.
pub struct ArgumentStore([Entry; COUNT]);

impl ArgumentStore {
    #[allow(clippy::large_unopt_stack_frames, reason = "this is for a static")]
    pub const fn new() -> Self {
        Self(
            [const {
                Entry {
                    program_id: ProgramId::INVALID,
                    size: 0,
                    arguments: [0; BUFFER_SIZE],
                }
            }; COUNT],
        )
    }

    #[doc(alias = "FindIndex")]
    fn position(&self, program_id: ProgramId) -> Option<usize> {
        let mut entries = self.0.iter();
        entries.position(|entry| entry.program_id == program_id)
    }

    /// Returns the entry of a program or a free one.
    fn position_or_free(&self, program_id: ProgramId) -> Result<usize> {
        self.position(program_id)
            .or_else(|| self.position(ProgramId::INVALID))
            .ok_or(ldr::ARGUMENT_COUNT_OVERFLOW)
    }

    pub fn get(&self, program_id: ProgramId) -> Option<&[u8]> {
        Some(self.0[self.position(program_id)?].arguments())
    }

    pub fn set(&mut self, program_id: ProgramId, arguments: &[u8]) -> Result {
        if arguments.len() >= BUFFER_SIZE {
            return Err(ldr::ARGUMENT_OVERFLOW);
        }
        let index = self.position_or_free(program_id)?;
        self.0[index].set(program_id, arguments);
        Ok(())
    }

    /// Gives a program the arguments of another one, if that has any.
    pub fn copy(&mut self, from: ProgramId, to: ProgramId) -> Result {
        if let Some(source) = self.position(from) {
            let target = self.position_or_free(to)?;
            if let Ok([source, target]) = self.0.get_disjoint_mut([source, target]) {
                target.set(to, source.arguments());
            }
        }
        Ok(())
    }

    #[doc(alias = "Flush")]
    pub fn clear(&mut self) {
        for entry in &mut self.0 {
            entry.program_id = ProgramId::INVALID;
        }
    }
}

impl fmt::Debug for ArgumentStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let used = self.0.iter().map(|entry| entry.program_id);
        f.debug_list()
            .entries(used.filter(|&id| id != ProgramId::INVALID))
            .finish()
    }
}
