// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

use ams_compression::zstd;
use ams_fs::ContentAttributes;
use ams_fssystem_fs::external_code;
use ams_ldr::{
    AcidFlags, CreateProcessFlags, IDebugMonitorInterface, IProcessManagerInterface,
    IShellInterface, ModuleInfo, PinId, ProgramAttributes, ProgramInfo,
};
use ams_ncm_types::{ContentMetaPlatform, ProgramId, ProgramLocation, StorageId, SystemProgramId};
use ams_os::Mutex;
use ams_results::{Result, ldr};
use ams_sf::{CopyHandle, InPointerBuffer, OutMoveHandle, OutPointerArray, OutStruct};
use ams_sm::OverrideStatus;
use ams_svc_user::{Handle, OwnedHandle};

use crate::System;
use crate::arguments::ArgumentStore;
use crate::code::Code;
use crate::launch_record::LaunchRecord;
use crate::meta::{AcidModuli, MetaCache, Policy};
use crate::modules::{check_modules, find_modules};
use crate::pins::Pins;
use crate::process::create_process;

struct State {
    arguments: ArgumentStore,
    pins: Pins,
    #[doc(alias = "g_meta_loader_for_code")]
    meta: MetaCache,
    #[doc(alias = "g_meta_loader_for_bdll")]
    browser_core_dll_meta: MetaCache,
    #[doc(alias = "g_zstd_dctx_workspace")]
    workspace: zstd::Workspace,
}

/// Turns the files of programs into processes. This is the object behind all three services.
#[doc(alias = "LoaderService")]
pub struct Loader<S> {
    system: S,
    moduli: AcidModuli,
    is_verification_enabled: AtomicBool,
    launch_record: LaunchRecord,
    state: Mutex<State>,
}

impl<S> fmt::Debug for Loader<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Loader")
            .field("launch_record", &self.launch_record)
            .finish_non_exhaustive()
    }
}

#[doc(alias = "IsValidProgramAttributes")]
fn check_attributes(attributes: &ProgramAttributes) -> Result {
    let is_valid = attributes.platform == ContentMetaPlatform::NX
        && attributes.content_attributes == ContentAttributes::empty();
    is_valid
        .then_some(())
        .ok_or(ldr::INVALID_PROGRAM_ATTRIBUTES)
}

impl<S> Loader<S> {
    /// This can be in a `static`. It is too large for most stacks.
    #[allow(clippy::large_unopt_stack_frames, reason = "this is for a static")]
    pub const fn new(system: S, moduli: AcidModuli) -> Self {
        Self {
            system,
            moduli,
            is_verification_enabled: AtomicBool::new(true),
            launch_record: LaunchRecord::new(),
            state: Mutex::new(State {
                arguments: ArgumentStore::new(),
                pins: Pins::new(),
                meta: MetaCache::new(),
                browser_core_dll_meta: MetaCache::new(),
                workspace: zstd::Workspace::new(),
            }),
        }
    }

    pub const fn system(&self) -> &S {
        &self.system
    }

    /// Returns whether a program started before the home menu, or is the home menu. This does not
    /// wait for a program that is being loaded.
    pub fn has_launched(&self, program_id: ProgramId) -> bool {
        self.launch_record.contains(program_id)
    }
}

impl<S: System> Loader<S> {
    fn policy(&self) -> Policy<'_> {
        Policy {
            moduli: &self.moduli,
            is_development: self.system.is_development(),
            is_verification_enabled: self.is_verification_enabled.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn program_info(
        &self,
        location: ProgramLocation,
        attributes: ProgramAttributes,
    ) -> Result<(ProgramInfo, OverrideStatus)> {
        check_attributes(&attributes)?;
        let state = &mut *self.state.lock();
        let status = self.system.capture_override_status(location.program_id);
        let code = Code::open(&self.system, &location, &attributes, status)?;
        let meta = state.meta.load(&self.policy(), &location, status, &code)?;
        let info = meta.program_info()?;

        // `Meta::load` gives a program the ID of its location, so this is not the case yet.
        if info.program_id != location.program_id {
            if location.storage_id != StorageId::NONE {
                self.system.redirect_program_path(
                    location.storage_id,
                    info.program_id,
                    &code.path,
                )?;
            }
            let arguments = &mut state.arguments;
            arguments.copy(location.program_id, info.program_id)?;
        }
        Ok((info, status))
    }

    pub(crate) fn set_arguments(&self, program_id: ProgramId, arguments: &[u8]) -> Result {
        self.state.lock().arguments.set(program_id, arguments)
    }

    fn load_program(
        &self,
        id: PinId,
        options: CreateProcessFlags,
        resource_limit: Handle,
        attributes: ProgramAttributes,
    ) -> Result<OutMoveHandle> {
        check_attributes(&attributes)?;
        let state = &mut *self.state.lock();
        let (location, status) = state.pins.program(id)?;
        let policy = self.policy();
        let code = Code::open(&self.system, &location, &attributes, status)?;
        let meta = state.meta.get_or_load(&policy, &location, status, &code)?;
        meta.check(&policy, &code.verification_data)?;

        let browser_core_dll = match meta.acid.flags.contains(AcidFlags::LOAD_BROWSER_CORE_DLL) {
            true => {
                let location = ProgramLocation::new(
                    SystemProgramId::BROWSER_CORE_DLL.into(),
                    StorageId::BUILT_IN_SYSTEM,
                );
                // Both programs get the same overrides.
                let code = Code::open(&self.system, &location, &attributes, status)?;
                state
                    .browser_core_dll_meta
                    .get_or_load(&policy, &location, status, &code)?
                    .check(&policy, &code.verification_data)?;
                Some(code)
            }
            false => None,
        };

        let modules = find_modules(&code, browser_core_dll.as_ref())?;
        check_modules(&modules, meta.acid.flags)?;
        let (process, layout) = create_process(
            &self.system,
            meta,
            &modules,
            state.arguments.get(location.program_id),
            options,
            resource_limit,
            &mut state.workspace,
        )?;

        let process_id = ams_svc_user::process_id(process.raw())?;
        let infos = modules.iter().zip(&layout.modules);
        let infos = infos.map(|(module, region)| ModuleInfo {
            module_id: module.header.module_id,
            address: region.address,
            size: region.size,
        });
        state.pins.set_process(id, process_id, infos)?;
        if status.is_hbl() {
            // The program also starts without this.
            let _ = self.redirect_html_document(&location);
        }
        external_code::destroy(location.program_id);
        self.launch_record.insert(location.program_id);
        Ok(process.into())
    }

    /// Gives the homebrew loader a document, which the web applet needs. Any content will do, so
    /// this is the one with the program.
    #[doc(alias = "RedirectHtmlDocumentPathForHbl")]
    fn redirect_html_document(&self, location: &ProgramLocation) -> Result {
        let ProgramLocation {
            program_id,
            storage_id,
            ..
        } = *location;
        if self
            .system
            .html_document_path(storage_id, program_id)
            .is_ok()
        {
            return Ok(());
        }
        let path = self.system.program_path(storage_id, program_id)?;
        self.system
            .redirect_html_document_path(storage_id, program_id, &path)
    }
}

impl<S: System> IProcessManagerInterface for Loader<S> {
    fn create_process(
        &self,
        id: PinId,
        flags: CreateProcessFlags,
        resource_limit: CopyHandle,
        attributes: ProgramAttributes,
    ) -> Result<OutMoveHandle> {
        let resource_limit = resource_limit.0.as_ref();
        let resource_limit = resource_limit.map_or(Handle::INVALID, OwnedHandle::raw);
        self.load_program(id, flags, resource_limit, attributes)
    }

    fn get_program_info(
        &self,
        mut info: OutStruct<'_, ProgramInfo>,
        location: ProgramLocation,
        attributes: ProgramAttributes,
    ) -> Result {
        info.write(&self.program_info(location, attributes)?.0);
        Ok(())
    }

    fn pin_program(&self, location: ProgramLocation) -> Result<PinId> {
        self.pin_program_with_override(location, OverrideStatus::default())
    }

    fn unpin_program(&self, id: PinId) -> Result {
        self.state.lock().pins.remove(id)
    }

    fn set_enabled_program_verification(&self, is_enabled: bool) -> Result {
        if self.system.is_development() {
            self.is_verification_enabled
                .store(is_enabled, Ordering::Relaxed);
        }
        Ok(())
    }

    fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool> {
        Ok(self.has_launched(program_id))
    }

    fn get_program_info_with_override(
        &self,
        mut info: OutStruct<'_, ProgramInfo>,
        location: ProgramLocation,
        attributes: ProgramAttributes,
    ) -> Result<OverrideStatus> {
        let (program_info, status) = self.program_info(location, attributes)?;
        info.write(&program_info);
        Ok(status)
    }

    fn pin_program_with_override(
        &self,
        location: ProgramLocation,
        override_status: OverrideStatus,
    ) -> Result<PinId> {
        self.state.lock().pins.insert(location, override_status)
    }
}

impl<S: System> IDebugMonitorInterface for Loader<S> {
    fn set_program_argument_deprecated(
        &self,
        program_id: ProgramId,
        arguments: InPointerBuffer<'_>,
        size: u32,
    ) -> Result {
        IShellInterface::set_program_argument_deprecated(self, program_id, arguments, size)
    }

    fn set_program_argument(
        &self,
        program_id: ProgramId,
        arguments: InPointerBuffer<'_>,
    ) -> Result {
        IShellInterface::set_program_argument(self, program_id, arguments)
    }

    fn flush_arguments(&self) -> Result {
        IShellInterface::flush_arguments(self)
    }

    fn get_process_module_info(
        &self,
        mut modules: OutPointerArray<'_, ModuleInfo>,
        process_id: u64,
    ) -> Result<u32> {
        let state = self.state.lock();
        let found = state.pins.modules(process_id)?;
        let count = found.len().min(modules.len());
        for (index, module) in found[..count].iter().enumerate() {
            modules.set(index, module);
        }
        Ok(count as u32)
    }

    fn has_launched_boot_program(&self, program_id: ProgramId) -> Result<bool> {
        Ok(self.has_launched(program_id))
    }
}

impl<S: System> IShellInterface for Loader<S> {
    fn set_program_argument_deprecated(
        &self,
        program_id: ProgramId,
        arguments: InPointerBuffer<'_>,
        size: u32,
    ) -> Result {
        let arguments = arguments.as_slice();
        let size = arguments.len().min(size as usize);
        self.set_arguments(program_id, &arguments[..size])
    }

    fn set_program_argument(
        &self,
        program_id: ProgramId,
        arguments: InPointerBuffer<'_>,
    ) -> Result {
        self.set_arguments(program_id, arguments.as_slice())
    }

    fn flush_arguments(&self) -> Result {
        self.state.lock().arguments.clear();
        Ok(())
    }

    fn register_external_code(&self, program_id: ProgramId) -> Result<OutMoveHandle> {
        external_code::create(program_id).map(OutMoveHandle::from)
    }

    fn unregister_external_code(&self, program_id: ProgramId) {
        external_code::destroy(program_id);
    }
}
