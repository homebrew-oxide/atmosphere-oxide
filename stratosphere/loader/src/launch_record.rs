// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::{ProgramId, SystemAppletId};
use ams_os::Mutex;

#[doc(alias = "MaxBootPrograms")]
const COUNT_MAX: usize = 0x50;

#[derive(Debug)]
struct Programs {
    ids: [ProgramId; COUNT_MAX],
    count: usize,
    #[doc(alias = "g_boot_programs_done")]
    is_complete: bool,
}

/// The programs that started before the home menu, and the home menu itself.
#[derive(Debug)]
pub struct LaunchRecord(Mutex<Programs>);

impl LaunchRecord {
    pub const fn new() -> Self {
        Self(Mutex::new(Programs {
            ids: [ProgramId::INVALID; COUNT_MAX],
            count: 0,
            is_complete: false,
        }))
    }

    #[doc(alias = "HasLaunchedBootProgram")]
    pub fn contains(&self, program_id: ProgramId) -> bool {
        self.0.lock().ids.contains(&program_id)
    }

    /// Adds a program that has a process now.
    ///
    /// # Panics
    ///
    /// Panics if there are too many of them.
    #[doc(alias = "SetLaunchedBootProgram")]
    pub fn insert(&self, program_id: ProgramId) {
        let programs = &mut *self.0.lock();
        if programs.is_complete {
            return;
        }
        assert!(programs.count < COUNT_MAX, "too many boot programs");
        programs.ids[programs.count] = program_id;
        programs.count += 1;
        programs.is_complete = program_id == SystemAppletId::QLAUNCH.into();
    }
}
