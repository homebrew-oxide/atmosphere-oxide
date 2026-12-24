// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ldr::{ModuleInfo, PinId};
use ams_ncm_types::ProgramLocation;
use ams_results::{Result, ldr};
use ams_sm::OverrideStatus;
use bytemuck::Zeroable;

const PROGRAM_COUNT: usize = 0x40;
const MODULE_COUNT: usize = 0x20;

/// A program that has a process or gets one soon.
#[doc(alias = "ProcessInfo")]
#[derive(Clone, Copy, Debug)]
struct Pin {
    id: PinId,
    location: ProgramLocation,
    override_status: OverrideStatus,
    /// Zero before the process exists.
    process_id: u64,
    modules: [ModuleInfo; MODULE_COUNT],
    module_count: usize,
}

/// The programs that the process manager uses, and the modules in their processes.
#[doc(alias = "RoManager")]
#[derive(Debug)]
pub struct Pins {
    pins: [Option<Pin>; PROGRAM_COUNT],
    last_id: u64,
}

impl Pins {
    pub const fn new() -> Self {
        Self {
            pins: [None; PROGRAM_COUNT],
            last_id: 0,
        }
    }

    #[doc(alias = "Allocate")]
    pub fn insert(
        &mut self,
        location: ProgramLocation,
        override_status: OverrideStatus,
    ) -> Result<PinId> {
        let free = self.pins.iter_mut().find(|pin| pin.is_none());
        let free = free.ok_or(ldr::MAX_PROCESS)?;
        self.last_id += 1;
        let id = PinId(self.last_id);
        *free = Some(Pin {
            id,
            location,
            override_status,
            process_id: 0,
            modules: [ModuleInfo::zeroed(); MODULE_COUNT],
            module_count: 0,
        });
        Ok(id)
    }

    fn find(&mut self, id: PinId) -> Result<&mut Option<Pin>> {
        let mut pins = self.pins.iter_mut();
        pins.find(|pin| pin.as_ref().is_some_and(|pin| pin.id == id))
            .ok_or(ldr::NOT_PINNED)
    }

    #[doc(alias = "Free")]
    pub fn remove(&mut self, id: PinId) -> Result {
        *self.find(id)? = None;
        Ok(())
    }

    #[doc(alias = "GetProgramLocationAndStatus")]
    pub fn program(&mut self, id: PinId) -> Result<(ProgramLocation, OverrideStatus)> {
        let pin = self.find(id)?.as_ref().expect("it is pinned");
        Ok((pin.location, pin.override_status))
    }

    /// Remembers the modules of the process of a program.
    ///
    /// # Panics
    ///
    /// Panics if a process has more modules than there are files for them.
    #[doc(alias("RegisterProcess", "AddNso"))]
    pub fn set_process(
        &mut self,
        id: PinId,
        process_id: u64,
        modules: impl Iterator<Item = ModuleInfo>,
    ) -> Result {
        let pin = self.find(id)?.as_mut().expect("it is pinned");
        pin.process_id = process_id;
        pin.module_count = 0;
        for module in modules {
            pin.modules[pin.module_count] = module;
            pin.module_count += 1;
        }
        Ok(())
    }

    #[doc(alias = "GetProcessModuleInfo")]
    pub fn modules(&self, process_id: u64) -> Result<&[ModuleInfo]> {
        let mut pins = self.pins.iter().flatten();
        let pin = pins.find(|pin| pin.process_id == process_id);
        let pin = pin.ok_or(ldr::NOT_PINNED)?;
        Ok(&pin.modules[..pin.module_count])
    }
}
