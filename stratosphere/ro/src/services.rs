// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_ldr::ModuleInfo;
use ams_os::Mutex;
use ams_results::ro;
use ams_ro::{IDebugMonitorInterface, IRoInterface, NrrKind};
use ams_sf::{ClientProcessId, CopyHandle, OutArray, Result};

use crate::{RelocatableObjects, System};

/// The numbers of sessions.
pub mod limits {
    pub const DEBUG_MONITOR: usize = 2;
    pub const USER: usize = 2;
    pub const JIT_PLUGIN: usize = 2;
    pub const SESSIONS: usize = DEBUG_MONITOR + USER + JIT_PLUGIN;
}

/// A session of `ldr:ro` or `ro:1`. It ends the use of the service by its process.
pub struct RoService<S: System> {
    modules: &'static RelocatableObjects<S>,
    kind: NrrKind,
    process_id: Mutex<Option<u64>>,
}

impl<S: System> fmt::Debug for RoService<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RoService")
            .field("kind", &self.kind)
            .field("process_id", &*self.process_id.lock())
            .finish_non_exhaustive()
    }
}

impl<S: System> RoService<S> {
    /// Makes a session for clients with lists of this kind.
    pub const fn new(modules: &'static RelocatableObjects<S>, kind: NrrKind) -> Self {
        Self {
            modules,
            kind,
            process_id: Mutex::new(None),
        }
    }

    /// Returns the ID of the client if it is the process that uses the session.
    #[doc(alias = "ValidateProcess")]
    fn check(&self, client: ClientProcessId) -> Result<u64> {
        match *self.process_id.lock() {
            Some(process_id) if process_id == client.0 => Ok(process_id),
            _ => Err(ro::INVALID_PROCESS),
        }
    }
}

impl<S: System> Drop for RoService<S> {
    fn drop(&mut self) {
        if let Some(process_id) = *self.process_id.lock() {
            self.modules.unregister_process(process_id);
        }
    }
}

impl<S: System> IRoInterface for RoService<S> {
    fn map_manual_load_module_memory(
        &self,
        client: ClientProcessId,
        nro_address: u64,
        nro_size: u64,
        bss_address: u64,
        bss_size: u64,
    ) -> Result<u64> {
        let process_id = self.check(client)?;
        self.modules
            .load_module(process_id, (nro_address, nro_size), (bss_address, bss_size))
    }

    fn unmap_manual_load_module_memory(&self, client: ClientProcessId, nro_address: u64) -> Result {
        self.modules.unload_module(self.check(client)?, nro_address)
    }

    fn register_module_info(
        &self,
        client: ClientProcessId,
        nrr_address: u64,
        nrr_size: u64,
    ) -> Result {
        let (process_id, kind) = (self.check(client)?, Some(NrrKind::USER));
        self.modules
            .register_list(process_id, None, nrr_address, nrr_size, kind)
    }

    fn unregister_module_info(&self, client: ClientProcessId, nrr_address: u64) -> Result {
        self.modules
            .unregister_list(self.check(client)?, nrr_address)
    }

    fn register_process_handle(&self, client: ClientProcessId, process: CopyHandle) -> Result {
        let process = process.0.ok_or(ro::INVALID_PROCESS)?;
        self.modules.register_process(process, client.0)?;
        if let Some(previous) = self.process_id.lock().replace(client.0) {
            self.modules.unregister_process(previous);
        }
        Ok(())
    }

    fn register_module_info_with_user_process_handle(
        &self,
        client: ClientProcessId,
        nrr_address: u64,
        nrr_size: u64,
        process: CopyHandle,
    ) -> Result {
        let process_id = self.check(client)?;
        let kind = Some(self.kind).filter(|&kind| kind == NrrKind::JIT_PLUGIN);
        let process = process.0.as_ref().map(|process| process.raw());
        self.modules
            .register_list(process_id, process, nrr_address, nrr_size, kind)
    }
}

/// All sessions of `ro:dmnt`.
#[derive(Debug)]
pub struct DebugMonitorService<S: System>(pub &'static RelocatableObjects<S>);

impl<S: System> IDebugMonitorInterface for DebugMonitorService<S> {
    fn get_process_module_info(
        &self,
        modules: OutArray<'_, ModuleInfo>,
        process_id: u64,
    ) -> Result<u32> {
        if i32::try_from(modules.len()).is_err() {
            return Err(ro::INVALID_SIZE);
        }
        Ok(self.0.process_modules(modules, process_id))
    }
}
