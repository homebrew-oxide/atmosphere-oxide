// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fatal::{CpuContext, Policy};
use ams_ncm_types::ProgramId;
use ams_os::{ClearMode, Event};
use ams_results::Error;

use crate::Config;

/// The most bytes that a [`Crash`] has of each part of the memory.
pub const DUMP_SIZE: usize = 0x100;

/// What is known about a crash.
#[doc(alias = "ThrowContext")]
#[derive(Clone, Debug)]
pub struct Crash {
    #[doc(alias = "result")]
    pub error: Error,
    pub policy: Policy,
    /// The program that crashed.
    pub program_id: ProgramId,
    /// The program that told this one about it.
    #[doc(alias = "throw_program_id")]
    pub reporter: ProgramId,
    /// Whether the reporter is `creport`, which writes a report of its own.
    pub is_creport: bool,
    /// The name of the process, which ends at the first zero.
    #[doc(alias = "proc_name")]
    pub process_name: [u8; 12],
    #[doc(alias = "cpu_ctx")]
    pub cpu_context: CpuContext,
    pub stack_dump_size: usize,
    #[doc(alias = "stack_dump_base")]
    pub stack_dump_address: u64,
    pub stack_dump: [u8; DUMP_SIZE],
    /// Zero if there is no dump of the thread-local region.
    pub tls_address: u64,
    pub tls_dump: [u8; DUMP_SIZE],
}

impl Crash {
    pub fn new(error: Error, policy: Policy, cpu_context: CpuContext) -> Self {
        Self {
            error,
            policy,
            program_id: ProgramId::INVALID,
            reporter: ProgramId::INVALID,
            is_creport: false,
            process_name: [0; 12],
            cpu_context,
            stack_dump_size: 0,
            stack_dump_address: 0,
            stack_dump: [0; DUMP_SIZE],
            tls_address: 0,
            tls_dump: [0; DUMP_SIZE],
        }
    }

    /// Returns the name of the process without the zeros at the end.
    pub fn process_name(&self) -> &[u8] {
        let mut parts = self.process_name.split(|&byte| byte == 0);
        parts.next().unwrap_or_default()
    }
}

/// What the tasks that deal with a crash share.
#[derive(Debug)]
pub struct Incident {
    pub crash: Crash,
    pub config: Config,
    /// Signaled when the report is on the SD card.
    #[doc(alias = "erpt_event")]
    pub report_done: Event,
    /// Signaled when the battery has enough power for the screen.
    #[doc(alias = "battery_event")]
    pub battery_checked: Event,
}

impl Incident {
    pub fn new(crash: Crash, config: Config) -> Self {
        Self {
            crash,
            config,
            report_done: Event::new(false, ClearMode::Manual),
            battery_checked: Event::new(false, ClearMode::Manual),
        }
    }
}
