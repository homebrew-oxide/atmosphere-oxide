// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The lists and modules of all processes.

use alloc::vec::Vec;
use core::fmt;

use ams_ldr::ModuleInfo;
use ams_ncm_types::ProgramId;
use ams_os::memory::ProcessMemoryRegion;
use ams_os::{MEMORY_PAGE_SIZE, Mutex, program_id};
use ams_results::{Error, Result, os, ro};
use ams_ro::{ModuleId, NroFlags, NroHeader, NrrKind};
use ams_sf::OutArray;
use ams_svc::MemoryPermission;
use ams_svc_user::{Handle, OwnedHandle, process_id};

use crate::nrr::{CertificationModuli, Nrr, User};
use crate::{System, nro};

/// The largest number of processes that use the service at the same time.
#[doc(alias = "MaxSessions")]
const MAX_PROCESSES: usize = 3;
#[doc(alias = "MaxNrrInfos")]
const MAX_LISTS: usize = 0x40;
#[doc(alias = "MaxNroInfos")]
const MAX_MODULES: usize = 0x40;

/// A module that a process loaded.
#[doc(alias = "NroInfo")]
struct Nro {
    id: ModuleId,
    address: u64,
    file: ProcessMemoryRegion,
    bss: ProcessMemoryRegion,
    text_size: u64,
    is_compressed: bool,
}

/// Values that keep their place while others come and go.
struct Slots<T, const MAX: usize>(Vec<Option<T>>);

impl<T, const MAX: usize> Slots<T, MAX> {
    fn iter(&self) -> impl Iterator<Item = &T> {
        self.0.iter().flatten()
    }

    /// Returns the first free place, or nothing if all are taken.
    fn free(&mut self) -> Option<&mut Option<T>> {
        let index = match self.0.iter().position(Option::is_none) {
            Some(index) => index,
            None if self.0.len() < MAX => {
                self.0.push(None);
                self.0.len() - 1
            }
            None => return None,
        };
        Some(&mut self.0[index])
    }

    /// Removes the first value for which `is_it` returns true.
    fn take(&mut self, is_it: impl Fn(&T) -> bool) -> Option<T> {
        self.0
            .iter_mut()
            .find_map(|slot| slot.take_if(|value| is_it(value)))
    }
}

/// What a process registered.
#[doc(alias = "ProcessContext")]
struct Context<M> {
    process: OwnedHandle,
    process_id: u64,
    lists: Slots<Nrr<M>, MAX_LISTS>,
    modules: Slots<Nro, MAX_MODULES>,
}

/// The lists and modules of all processes that use the service.
pub struct RelocatableObjects<S: System> {
    system: S,
    moduli: CertificationModuli,
    contexts: Mutex<[Option<Context<S::Memory>>; MAX_PROCESSES]>,
}

impl<S: System> fmt::Debug for RelocatableObjects<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelocatableObjects").finish_non_exhaustive()
    }
}

fn check_address(address: u64) -> Result {
    match address.is_multiple_of(MEMORY_PAGE_SIZE as u64) {
        true => Ok(()),
        false => Err(ro::INVALID_ADDRESS),
    }
}

/// Returns the region if it can have pages.
#[doc(alias = "ValidateAddressAndSize")]
fn region(address: u64, size: u64) -> Result<ProcessMemoryRegion> {
    check_address(address)?;
    if !size.is_multiple_of(MEMORY_PAGE_SIZE as u64) || address.checked_add(size).is_none() {
        return Err(ro::INVALID_SIZE);
    }
    Ok(ProcessMemoryRegion { address, size })
}

#[doc(alias = "ValidateAddressAndNonZeroSize")]
fn region_with_content(address: u64, size: u64) -> Result<ProcessMemoryRegion> {
    let region = region(address, size)?;
    match size {
        0 => Err(ro::INVALID_SIZE),
        _ => Ok(region),
    }
}

fn convert(error: Error) -> Error {
    match error {
        os::OUT_OF_ADDRESS_SPACE => ro::OUT_OF_ADDRESS_SPACE,
        error => error,
    }
}

/// Returns the regions that have pages. The first one always has.
#[doc(alias = "SetupNroProcessMemoryRegions")]
fn with_pages(regions: &[ProcessMemoryRegion; 2]) -> &[ProcessMemoryRegion] {
    match regions[1].size {
        0 => &regions[..1],
        _ => regions,
    }
}

impl<S: System> RelocatableObjects<S> {
    pub const fn new(system: S, moduli: CertificationModuli) -> Self {
        Self {
            system,
            moduli,
            contexts: Mutex::new([const { None }; MAX_PROCESSES]),
        }
    }

    pub fn system(&self) -> &S {
        &self.system
    }

    /// Lets a process use the service, which must have sent the handle itself.
    ///
    /// # Panics
    ///
    /// Panics if there are too many processes.
    pub fn register_process(&self, process: OwnedHandle, client: u64) -> Result {
        if process_id(process.raw()) != Ok(client) {
            return Err(ro::INVALID_PROCESS);
        }
        let mut contexts = self.contexts.lock();
        if contexts
            .iter()
            .flatten()
            .any(|context| context.process_id == client)
        {
            return Err(ro::INVALID_SESSION);
        }
        let context = contexts.iter_mut().find(|context| context.is_none());
        *context.expect("too many processes load modules") = Some(Context {
            process,
            process_id: client,
            lists: Slots(Vec::new()),
            modules: Slots(Vec::new()),
        });
        Ok(())
    }

    /// Forgets a process and gives it back the memory of its lists.
    pub fn unregister_process(&self, process_id: u64) {
        let mut contexts = self.contexts.lock();
        let context = contexts
            .iter_mut()
            .find_map(|context| context.take_if(|context| context.process_id == process_id));
        let Some(mut context) = context else {
            return;
        };
        while let Some(list) = context.lists.take(|_| true) {
            // The process probably has ended.
            let _ = self.unmap_list(list, context.process.raw());
        }
    }

    fn with_context<R>(
        &self,
        process_id: u64,
        f: impl FnOnce(&mut Context<S::Memory>) -> Result<R>,
    ) -> Result<R> {
        let mut contexts = self.contexts.lock();
        let mut contexts = contexts.iter_mut().flatten();
        let context = contexts.find(|context| context.process_id == process_id);
        f(context.ok_or(ro::INVALID_PROCESS)?)
    }

    /// Registers a list with the hashes of modules.
    ///
    /// The list must be for the program of `other_process`, or for the one of the process itself.
    #[doc(alias = "RegisterModuleInfo")]
    pub fn register_list(
        &self,
        process_id: u64,
        other_process: Option<Handle>,
        address: u64,
        size: u64,
        kind: Option<NrrKind>,
    ) -> Result {
        self.with_context(process_id, |context| {
            let process = context.process.raw();
            let program_id = program_id(other_process.unwrap_or(process));
            let user = User {
                program_id: ProgramId(program_id.map_err(|_| ro::INVALID_PROCESS)?),
                kind,
            };
            let heap = region_with_content(address, size)?;
            let slot = context.lists.free().ok_or(ro::TOO_MANY_NRR)?;

            let code_address = self.system.map_code(process, &[heap]).map_err(convert)?;
            // SAFETY: The process cannot access its code before it gets a permission. It never does
            // for a list.
            let list = unsafe { self.system.map(process, code_address, size as usize) };
            let list = list.map_err(convert).and_then(|list| {
                Nrr::new(&self.system, &self.moduli, list, user, heap, code_address)
            });
            match list {
                Ok(list) => *slot = Some(list),
                Err(error) => {
                    ams_os::expect_success(self.system.unmap_code(process, code_address, &[heap]));
                    return Err(error);
                }
            }
            Ok(())
        })
    }

    #[doc(alias = "UnregisterModuleInfo")]
    pub fn unregister_list(&self, process_id: u64, address: u64) -> Result {
        self.with_context(process_id, |context| {
            check_address(address)?;
            let list = context.lists.take(|list| list.heap.address == address);
            self.unmap_list(list.ok_or(ro::NOT_REGISTERED)?, context.process.raw())
        })
    }

    #[doc(alias = "UnmapNrr")]
    fn unmap_list(&self, list: Nrr<S::Memory>, process: Handle) -> Result {
        let (code_address, heap) = (list.code_address, list.heap);
        drop(list);
        self.system.unmap_code(process, code_address, &[heap])
    }

    /// Makes a module that is in the memory of a process executable, and returns its address.
    #[doc(alias = "MapManualLoadModuleMemory")]
    pub fn load_module(
        &self,
        process_id: u64,
        (nro_address, nro_size): (u64, u64),
        (bss_address, bss_size): (u64, u64),
    ) -> Result<u64> {
        self.with_context(process_id, |context| {
            let file = region_with_content(nro_address, nro_size)?;
            let bss = region(bss_address, bss_size)?;
            nro_size.checked_add(bss_size).ok_or(ro::INVALID_SIZE)?;
            if context.modules.free().is_none() {
                return Err(ro::TOO_MANY_NRO);
            }

            let process = context.process.raw();
            let regions = [file, bss];
            let regions = with_pages(&regions);
            let address = self.system.map_code(process, regions).map_err(convert)?;
            let header = match self.prepare_module(context, address, file.size, bss.size) {
                Ok(header) => header,
                Err(error) => {
                    let _ = self.system.unmap_code(process, address, regions);
                    return Err(error);
                }
            };
            *context.modules.free().expect("one was free") = Some(Nro {
                id: header.module_id,
                address,
                file,
                bss,
                text_size: header.text_size.into(),
                is_compressed: header.flags.contains(NroFlags::COMPRESS),
            });
            Ok(address)
        })
    }

    /// Checks a module that is mapped as code, and gives the process access to it.
    #[doc(alias = "ParseNro")]
    fn prepare_module(
        &self,
        context: &Context<S::Memory>,
        address: u64,
        file_size: u64,
        bss_size: u64,
    ) -> Result<NroHeader> {
        let process = context.process.raw();
        let size = (file_size + bss_size) as usize;
        // SAFETY: The process cannot access its code before it gets a permission below.
        let module = unsafe { self.system.map(process, address, size) };
        let mut module = module.map_err(convert)?;
        let header = nro::prepare(
            &mut module,
            file_size as usize,
            |hash| context.lists.iter().any(|list| list.contains(hash)),
            |id| context.modules.iter().any(|module| module.id == *id),
        )?;
        self.system
            .apply_patches(header.module_id, &mut module[..file_size as usize]);
        drop(module);
        self.set_permissions(process, address, &header)?;
        Ok(header)
    }

    #[doc(alias = "SetNroPerms")]
    fn set_permissions(&self, process: Handle, address: u64, header: &NroHeader) -> Result {
        let text_size = u64::from(header.text_size);
        let header_size = match header.flags.contains(NroFlags::ALIGNED_HEADER) {
            true => text_size.min(MEMORY_PAGE_SIZE as u64),
            false => 0,
        };
        let mut address = address;
        for (size, permission) in [
            (header_size, MemoryPermission::READ),
            (text_size - header_size, MemoryPermission::READ_EXECUTE),
            (header.ro_size.into(), MemoryPermission::READ),
            (
                u64::from(header.rw_size) + u64::from(header.bss_size),
                MemoryPermission::READ_WRITE,
            ),
        ] {
            if size > 0 {
                self.system
                    .set_permission(process, address, size, permission)?;
            }
            address += size;
        }
        Ok(())
    }

    /// Unloads a module, so that the process can use the memory for something else.
    #[doc(alias = "UnmapManualLoadModuleMemory")]
    pub fn unload_module(&self, process_id: u64, address: u64) -> Result {
        self.with_context(process_id, |context| {
            check_address(address)?;
            let process = context.process.raw();
            let is_it = |module: &Nro| module.address == address;
            let module = context.modules.iter().find(|module| is_it(module));
            let module = module.ok_or(ro::NOT_LOADED)?;
            if module.is_compressed && module.text_size > MEMORY_PAGE_SIZE as u64 {
                self.clear_code(process, module)?;
            }
            let module = context.modules.take(is_it).expect("it was there before");
            let regions = [module.file, module.bss];
            self.system
                .unmap_code(process, address, with_pages(&regions))
        })
    }

    /// Erases code that the process has never had in a readable form.
    fn clear_code(&self, process: Handle, module: &Nro) -> Result {
        let address = module.address + MEMORY_PAGE_SIZE as u64;
        let size = module.text_size - MEMORY_PAGE_SIZE as u64;
        self.system
            .set_permission(process, address, size, MemoryPermission::NONE)?;
        // SAFETY: The process has just lost its access.
        let mut code = unsafe { self.system.map(process, address, size as usize) }?;
        code.fill(0);
        Ok(())
    }

    /// Writes the modules of a process and returns their number.
    #[doc(alias = "GetProcessModuleInfo")]
    pub fn process_modules(&self, mut modules: OutArray<'_, ModuleInfo>, process_id: u64) -> u32 {
        let count = self.with_context(process_id, |context| {
            let mut count = 0;
            for (index, module) in (0..modules.len()).zip(context.modules.iter()) {
                let info = ModuleInfo {
                    module_id: module.id.0,
                    address: module.address,
                    size: module.file.size + module.bss.size,
                };
                modules.set(index, &info);
                count += 1;
            }
            Ok(count)
        });
        count.unwrap_or(0)
    }
}
