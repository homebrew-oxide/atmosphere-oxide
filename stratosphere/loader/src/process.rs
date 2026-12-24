// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Creates processes with their modules and arguments.

use alloc::vec::Vec;

use ams_compression::zstd;
use ams_ldr::{
    AcidFlags, CreateProcessFlags, NpdmFlags0, NpdmFlags1, PoolPartition, ProcessAddressSpace,
    ProgramArguments,
};
use ams_os::memory::{MEMORY_BLOCK_UNIT_SIZE, ProcessMemoryRegion};
use ams_os::{MEMORY_PAGE_SIZE, target_firmware};
use ams_results::{Result, ldr};
use ams_ro::ModuleId;
use ams_sf::TargetFirmware;
use ams_svc::{CreateProcessParameter, CreateProcessParameterFlag, MemoryPermission};
use ams_svc_user::{Handle, OwnedHandle};

use crate::meta::Meta;
use crate::modules::{Layout, Module};
use crate::patches::apply_embedded_patches;
use crate::{System, arguments};

const SYSTEM_RESOURCE_SIZE_MAX: u32 = 0x1FE0_0000;

#[doc(alias = "GetCreateProcessParameterFlags")]
fn process_flags(meta: &Meta, options: CreateProcessFlags) -> Result<CreateProcessParameterFlag> {
    let firmware = target_firmware();
    let (flags0, flags1) = (meta.npdm.flags0, meta.npdm.flags1);
    let mut flags = match meta.address_space() {
        ProcessAddressSpace::BIT_32 => CreateProcessParameterFlag::ADDRESS_SPACE_32_BIT,
        ProcessAddressSpace::BIT_64_36 => CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_36,
        ProcessAddressSpace::BIT_32_NO_RESERVED => {
            CreateProcessParameterFlag::ADDRESS_SPACE_32_BIT_NO_RESERVED
        }
        ProcessAddressSpace::BIT_64_39 => CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39,
        ProcessAddressSpace::BIT_64_42 => CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_42,
        _ => return Err(ldr::INVALID_META),
    };
    if firmware >= TargetFirmware::V5_0_0 {
        flags |= match meta.acid.flags.pool_partition() {
            // Without this difference homebrew that replaces an applet could not start.
            PoolPartition::APPLICATION if !meta.is_applet() => {
                CreateProcessParameterFlag::POOL_PARTITION_APPLICATION
            }
            PoolPartition::APPLICATION | PoolPartition::APPLET => {
                CreateProcessParameterFlag::POOL_PARTITION_APPLET
            }
            PoolPartition::SYSTEM => CreateProcessParameterFlag::POOL_PARTITION_SYSTEM,
            PoolPartition::SYSTEM_NON_SECURE => {
                CreateProcessParameterFlag::POOL_PARTITION_SYSTEM_NON_SECURE
            }
            _ => return Err(ldr::INVALID_META),
        };
    }

    let is_application = meta.is_application();
    for (flag, is_set) in [
        (
            CreateProcessParameterFlag::IS_64_BIT,
            flags0.contains(NpdmFlags0::IS_64_BIT_INSTRUCTION),
        ),
        (
            CreateProcessParameterFlag::ENABLE_JIT_DEBUG,
            options.contains(CreateProcessFlags::ENABLE_JIT_DEBUG),
        ),
        (
            CreateProcessParameterFlag::ENABLE_ASLR,
            !options.contains(CreateProcessFlags::DISABLE_ASLR),
        ),
        (CreateProcessParameterFlag::IS_APPLICATION, is_application),
        (
            CreateProcessParameterFlag::OPTIMIZE_MEMORY_ALLOCATION,
            is_application
                && firmware >= TargetFirmware::V7_0_0
                && flags0.contains(NpdmFlags0::OPTIMIZE_MEMORY_ALLOCATION),
        ),
        (
            CreateProcessParameterFlag::DEPRECATED_USE_SECURE_MEMORY,
            (TargetFirmware::V4_0_0..TargetFirmware::V5_0_0).contains(&firmware)
                && meta
                    .acid
                    .flags
                    .contains(AcidFlags::DEPRECATED_USE_SECURE_MEMORY),
        ),
        // Mesosphère knows the others in all versions.
        (
            CreateProcessParameterFlag::DISABLE_DEVICE_ADDRESS_SPACE_MERGE,
            flags0.contains(NpdmFlags0::DISABLE_DEVICE_ADDRESS_SPACE_MERGE),
        ),
        (
            CreateProcessParameterFlag::ENABLE_ADDRESS_SANITIZER,
            flags0.contains(NpdmFlags0::ENABLE_ADDRESS_SANITIZER),
        ),
        (
            CreateProcessParameterFlag::ENABLE_SHADOW_STACK,
            flags1.contains(NpdmFlags1::ENABLE_SHADOW_STACK),
        ),
    ] {
        if is_set {
            flags |= flag;
        }
    }
    Ok(flags)
}

/// Returns everything about a new process that does not depend on its modules.
#[doc(alias = "GetCreateProcessParameter")]
fn process_parameter(
    meta: &Meta,
    options: CreateProcessFlags,
    resource_limit: Handle,
) -> Result<CreateProcessParameter> {
    let npdm = &meta.npdm;
    let mut name = [0; 12];
    name[..11].copy_from_slice(&npdm.program_name[..11]);
    let mut parameter = CreateProcessParameter {
        name,
        version: npdm.version,
        program_id: meta.aci.program_id.0,
        resource_limit,
        flags: process_flags(meta, options)?,
        ..CreateProcessParameter::default()
    };
    if target_firmware() >= TargetFirmware::V3_0_0 {
        let size = npdm.system_resource_size;
        if !size.is_multiple_of(MEMORY_BLOCK_UNIT_SIZE as u32) {
            return Err(ldr::INVALID_SIZE);
        }
        // Like upstream this lets all address spaces with one of these bits pass, not only the one
        // that it names.
        let has_large_address_space = parameter
            .flags
            .intersects(CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39);
        if size != 0
            && (!has_large_address_space
                || !meta.is_application() && !meta.is_applet()
                || size > SYSTEM_RESOURCE_SIZE_MAX)
        {
            return Err(ldr::INVALID_META);
        }
        parameter.system_resource_num_pages = (size / MEMORY_PAGE_SIZE as u32) as i32;
    }
    Ok(parameter)
}

/// Returns the size of the memory for the arguments. The program can use what is left of it.
fn arguments_region_size(arguments: &[u8]) -> u64 {
    let header_size = 2 * size_of::<u32>();
    let size = header_size + 2 * arguments.len() + arguments::BUFFER_SIZE;
    size.next_multiple_of(MEMORY_PAGE_SIZE) as u64
}

/// Creates the process of a program, which has not started yet, and loads its modules.
#[doc(alias = "CreateProcessAndLoadAutoLoadModules")]
pub fn create_process(
    system: &impl System,
    meta: &Meta,
    modules: &[Module<'_>],
    arguments: Option<&[u8]>,
    options: CreateProcessFlags,
    resource_limit: Handle,
    workspace: &mut zstd::Workspace,
) -> Result<(OwnedHandle, Layout)> {
    let mut parameter = process_parameter(meta, options, resource_limit)?;
    let arguments_size = arguments.map(arguments_region_size);
    let random = |max| system.random(max);
    let layout = Layout::new(modules, arguments_size, parameter.flags, random)?;
    parameter.code_address = layout.code.address;
    parameter.code_num_pages = (layout.code.size / MEMORY_PAGE_SIZE as u64) as i32;

    let capabilities = meta.capabilities().as_chunks().0.iter();
    let capabilities: Vec<u32> = capabilities
        .map(|&bytes| u32::from_le_bytes(bytes))
        .collect();
    let process = system.create_process(&parameter, &capabilities)?;
    for (module, region) in modules.iter().zip(&layout.modules) {
        load_module(system, &process, module, region, &layout.code, workspace)?;
    }
    if let Some((region, arguments)) = layout.arguments.as_ref().zip(arguments) {
        write_arguments(system, &process, region, arguments)?;
    }
    Ok((process, layout))
}

#[doc(alias = "LoadAutoLoadModules")]
fn load_module(
    system: &impl System,
    process: &OwnedHandle,
    module: &Module<'_>,
    region: &ProcessMemoryRegion,
    code: &ProcessMemoryRegion,
    workspace: &mut zstd::Workspace,
) -> Result {
    let header = &module.header;
    let size = region.size as usize;
    let map_size = module.map_size(region, code) as usize;
    #[allow(unsafe_code)]
    // SAFETY: The process has not started, and only this function has its memory.
    let mut memory = unsafe { system.map(process.raw(), region.address, map_size) }?;
    module.load(&mut memory, size, workspace)?;

    let module_id = ModuleId(header.module_id);
    let module = &mut memory[..size];
    apply_embedded_patches(module_id, module, system.is_usb_30_force_enabled());
    system.apply_patches(module_id, module);
    drop(memory);

    let [text, read_only, read_write] = &header.segments;
    let read_write_size = u64::from(read_write.size) + u64::from(header.bss_size());
    for (offset, size, permission) in [
        (
            text.destination_offset,
            text.size.into(),
            MemoryPermission::READ_EXECUTE,
        ),
        (
            read_only.destination_offset,
            read_only.size.into(),
            MemoryPermission::READ,
        ),
        (
            read_write.destination_offset,
            read_write_size,
            MemoryPermission::READ_WRITE,
        ),
    ] {
        let size = size.next_multiple_of(MEMORY_PAGE_SIZE as u64);
        if size != 0 {
            let address = region.address + u64::from(offset);
            system.set_permission(process.raw(), address, size, permission)?;
        }
    }
    Ok(())
}

fn write_arguments(
    system: &impl System,
    process: &OwnedHandle,
    region: &ProcessMemoryRegion,
    arguments: &[u8],
) -> Result {
    let size = region.size as usize;
    #[allow(unsafe_code)]
    // SAFETY: As for modules.
    let mut memory = unsafe { system.map(process.raw(), region.address, size) }?;
    let (header, rest) = memory.split_at_mut(size_of::<ProgramArguments>());
    let content = ProgramArguments::new(region.size as u32, arguments.len() as u32);
    header.copy_from_slice(bytemuck::bytes_of(&content));
    let (written, rest) = rest.split_at_mut(arguments.len());
    written.copy_from_slice(arguments);
    // Compressed data of a module may have been here.
    rest.fill(0);
    drop(memory);
    system.set_permission(
        process.raw(),
        region.address,
        region.size,
        MemoryPermission::READ_WRITE,
    )
}
