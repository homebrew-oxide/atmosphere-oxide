// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use core::mem;

use ams_fssrv::{
    FileSystemProxy, ProgramRegistry, ProgramRegistryService, initialize_library, server,
};
use ams_fssystem::NcaKeys;
use ams_mem::StaticHeap;
use ams_os::expect_success;
use ams_runtime::exosphere::check_api_version;
use ams_runtime::{SystemModule, system_module};
use ams_sm::ServiceManager;
use ams_spl::{Fs, KeySource, Spl};
use ams_svc_user::{Handle, InitialProcessIdRangeInfo, SystemInfoType, system_info};

use crate::keys;

const EXP_HEAP_SIZE: usize = 0x18_0000;
#[doc(alias = "BufferPoolSize")]
const BUFFER_ALLOCATOR_SIZE: usize = 0x10_0000;

/// The original has two heaps, one of them only for the file systems that it opens.
#[global_allocator]
static HEAP: StaticHeap<{ EXP_HEAP_SIZE + BUFFER_ALLOCATOR_SIZE }> = StaticHeap::new();

static PROXY: FileSystemProxy = FileSystemProxy::new(None);

const HEADER_SIGN_1_KEY_MODULI_PROD: [Option<[u8; 0x100]>; 2] = [
    keys::FS_NCA_HEADER_1_SIGN_MODULUS_PROD_0,
    keys::FS_NCA_HEADER_1_SIGN_MODULUS_PROD_1,
];
const HEADER_SIGN_1_KEY_MODULI_DEV: [Option<[u8; 0x100]>; 2] = [
    keys::FS_NCA_HEADER_1_SIGN_MODULUS_DEV_0,
    keys::FS_NCA_HEADER_1_SIGN_MODULUS_DEV_1,
];

fn nca_keys(is_development: bool) -> NcaKeys {
    let moduli = match is_development {
        true => HEADER_SIGN_1_KEY_MODULI_DEV,
        false => HEADER_SIGN_1_KEY_MODULI_PROD,
    };
    let key_area_key_sources = [
        keys::FS_NCA_KEY_AREA_KEY_SOURCE_APPLICATION,
        keys::FS_NCA_KEY_AREA_KEY_SOURCE_OCEAN,
        keys::FS_NCA_KEY_AREA_KEY_SOURCE_SYSTEM,
    ];
    let header_keys = [
        keys::FS_NCA_ENCRYPTED_HEADER_KEY_0,
        keys::FS_NCA_ENCRYPTED_HEADER_KEY_1,
    ];
    NcaKeys {
        header_sign_1_key_moduli: moduli
            .map(|modulus| modulus.expect("built without the moduli for archives")),
        key_area_encryption_key_sources: key_area_key_sources
            .map(|source| KeySource(source.expect("built without the sources for key areas"))),
        header_encryption_key_source: KeySource(
            keys::FS_NCA_HEADER_KEK_SOURCE.expect("built without fs_nca_header_kek_source"),
        ),
        header_encrypted_encryption_keys: header_keys
            .map(|key| key.expect("built without the keys for headers")),
    }
}

fn initial_process_id(end: InitialProcessIdRangeInfo) -> u64 {
    let kind = SystemInfoType::INITIAL_PROCESS_ID_RANGE;
    expect_success(system_info(kind, Handle::INVALID, end.0))
}

struct FileSystemServices;

impl SystemModule for FileSystemServices {
    fn main() {
        let services = expect_success(ServiceManager::open());
        check_api_version();

        let spl: &'static Spl<Fs> = Box::leak(Box::new(expect_success(Spl::open(&services))));
        let creator = initialize_library(spl, &nca_keys(spl.is_development()));
        // No service opens archives yet, but the key slots stay taken.
        mem::forget(expect_success(creator));

        let first = initial_process_id(InitialProcessIdRangeInfo::MINIMUM);
        let last = initial_process_id(InitialProcessIdRangeInfo::MAXIMUM);
        let registry = Box::leak(Box::new(ProgramRegistry::new(first..=last)));
        let registry = Box::leak(Box::new(ProgramRegistryService::new(registry)));
        expect_success(server::register_services(&services, &PROXY, registry));
    }

    #[doc(alias = "Exit")]
    fn finalize() {
        panic!("exit called by an immortal process");
    }
}

system_module!(FileSystemServices, name = "fs");
