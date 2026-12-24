// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::{ProgramId, ProgramLocation, StorageId};
use ams_os::{current_process_id, current_program_id, expect_success};
use ams_sm::OverrideStatus;
use bytemuck::cast_slice;

use crate::system::{Kernel, Registry};

/// Asks for all permissions of the file system.
#[doc(alias = "PrivilegedFileAccessHeader")]
const FILE_ACCESS_HEADER: [u32; 7] = [1, 0, 0x8000_0000, 0x1C, 0, 0x1C, 0];
#[doc(alias = "PrivilegedFileAccessControl")]
const FILE_ACCESS_CONTROL: [u32; 11] = [
    1,
    0,
    0x8000_0000,
    0,
    0,
    u32::MAX,
    u32::MAX,
    0,
    0,
    u32::MAX,
    u32::MAX,
];
/// Allows a program to register and use all services.
#[doc(alias = "PrivilegedServiceAccessControl")]
const SERVICE_ACCESS_CONTROL: [u8; 4] = [0x80, b'*', 0x00, b'*'];

#[doc(alias = "ProcessCountMax")]
const MAX_PROCESSES: usize = 0x40;

/// Gives the programs that the kernel started all permissions.
///
/// Before 4.0.0 the file system server only knows some of them because of a bug. The service manager
/// also learns the IDs of their programs here.
pub fn register_privileged_processes(kernel: &impl Kernel, registry: &impl Registry) {
    let initial_processes = expect_success(kernel.initial_process_ids());
    let mut ids = [0; MAX_PROCESSES];
    let count = expect_success(kernel.process_ids(&mut ids));
    for id in ids[..count]
        .iter()
        .copied()
        .filter(|id| initial_processes.contains(id))
    {
        // The kernel does not let a process debug itself.
        let program_id = match id == current_process_id() {
            true => ProgramId(current_program_id()),
            false => expect_success(kernel.program_id(id)),
        };

        // Not every version of the services lets all of this succeed.
        let _ = registry.unregister_program(id);
        let _ = registry.register_program(
            id,
            ProgramLocation::new(ProgramId(id), StorageId::BUILT_IN_SYSTEM),
            cast_slice(&FILE_ACCESS_HEADER),
            cast_slice(&FILE_ACCESS_CONTROL),
        );
        let _ = registry.unregister_process(id);
        let _ = registry.register_process(
            id,
            program_id,
            OverrideStatus::default(),
            &SERVICE_ACCESS_CONTROL,
            &SERVICE_ACCESS_CONTROL,
        );
    }
}
