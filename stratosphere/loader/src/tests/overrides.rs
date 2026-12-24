// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Files that replace those of programs.

use ams_ldr::{AcidFlags, ProcessAddressSpace, ProgramInfoFlags};
use ams_ncm::Path;
use ams_results::{fs, ldr, lr};
use ams_ro::ModuleId;
use ams_sm::OverrideFlags;
use ams_svc::CreateProcessParameterFlag;

use super::files::*;
use super::*;

fn module(id: u8) -> Vec<u8> {
    NsoFile::new(id, [0x100; 3], 0, Compression::None).build()
}

fn package(npdm: &NpdmFile, main: u8) -> MockFileSystem {
    let files = MockFileSystem::new();
    files
        .add("/main.npdm", npdm.build())
        .add("/main", module(main));
    files
}

fn add_package(loader: &Loader<Console>, id: ProgramId, package: MockFileSystem) {
    let packages = &mut loader.system().settings.lock().packages;
    packages.insert(id, package);
}

fn set_override(loader: &Loader<Console>, flags: OverrideFlags) {
    let status = OverrideStatus {
        keys_held: 0x40,
        flags,
    };
    let overrides = &mut loader.system().settings.lock().overrides;
    overrides.insert(SYSTEM_ID, status);
}

/// Returns the first byte of the module that a program starts with.
fn main_of(loader: &Loader<Console>, location: ProgramLocation) -> Result<u8> {
    start(loader, location).map(|process| process.memory[0])
}

#[test]
fn packages_replace_all_files() {
    with_old_loader(|loader| {
        let files = install_system(loader);
        files.add("/rtld", module(9));
        assert_eq!(main_of(loader, SYSTEM), Ok(byte(9, 0, 0)));

        // The ID in a package does not matter.
        add_package(loader, SYSTEM_ID, package(&NpdmFile::new(ProgramId(5)), 2));
        let process = start(loader, SYSTEM).unwrap();
        assert_eq!(process.memory[0], byte(2, 0, 0));
        assert_eq!(process.memory.len(), 0x3000);
        assert_eq!(process.parameter.program_id, SYSTEM_ID.0);

        // These programs do not need installed files.
        loader.system().contents.lock().clear();
        assert_eq!(main_of(loader, SYSTEM), Ok(byte(2, 0, 0)));
        let nowhere = ProgramLocation::new(SYSTEM_ID, StorageId::NONE);
        assert_eq!(main_of(loader, nowhere), Ok(byte(2, 0, 0)));
        let unknown = ProgramLocation::new(ProgramId(6), StorageId::NONE);
        assert_eq!(main_of(loader, unknown), Err(fs::PATH_NOT_FOUND));
    });
}

#[test]
fn single_files_need_an_override() {
    with_old_loader(|loader| {
        install_system(loader);
        let files = package(&NpdmFile::new(SYSTEM_ID), 5);
        let redirected = &loader.system().settings;
        redirected.lock().redirected.insert(SYSTEM_ID, files);
        assert_eq!(main_of(loader, SYSTEM), Ok(byte(1, 0, 0)));
        set_override(loader, OverrideFlags::PROGRAM_SPECIFIC);
        assert_eq!(main_of(loader, SYSTEM), Ok(byte(5, 0, 0)));
        set_override(loader, OverrideFlags::empty());
        assert_eq!(main_of(loader, SYSTEM), Ok(byte(1, 0, 0)));
    });
}

#[test]
fn replaced_programs_still_need_good_original_ones() {
    with_loader(|loader| {
        let location = ProgramLocation::new(APPLICATION_ID, StorageId::BUILT_IN_USER);
        let mut content = small_program(APPLICATION_NPDM.clone());
        loader.system().install(location, &content);
        let files = package(&NpdmFile::new(APPLICATION_ID), 2);
        add_package(loader, APPLICATION_ID, files);
        let result = main_of(loader, location);
        assert_eq!(result, Err(ldr::INVALID_NCA_SIGNATURE));
        content.verification_data = *VERIFICATION_DATA;
        loader.system().install(location, &content);
        assert_eq!(main_of(loader, location), Ok(byte(2, 0, 0)));

        loader.system().contents.lock().clear();
        assert_eq!(main_of(loader, location), Err(fs::NOT_MOUNTED));
        // Applications always need them, others only if they are installed.
        let nowhere = ProgramLocation::new(APPLICATION_ID, StorageId::NONE);
        assert_eq!(main_of(loader, nowhere), Err(fs::NOT_MOUNTED));
        add_package(loader, SYSTEM_ID, package(&NpdmFile::new(SYSTEM_ID), 3));
        let nowhere = ProgramLocation::new(SYSTEM_ID, StorageId::NONE);
        assert_eq!(main_of(loader, nowhere), Ok(byte(3, 0, 0)));
    });
}

/// Installs a program and the homebrew loader that replaces it.
fn install_hbl(loader: &Loader<Console>, change: impl FnOnce(&mut NpdmFile)) {
    let mut original = NpdmFile::new(SYSTEM_ID);
    change(&mut original);
    loader
        .system()
        .install(SYSTEM, &small_program(original.build()));
    let mut hbl = NpdmFile::new(ProgramId(0x0100_0000_0000_100D));
    hbl.add_capability(APPLICATION);
    hbl.add_capability(capability(16, 1));
    loader.system().settings.lock().hbl = Some(package(&hbl, 8));
}

#[test]
fn the_homebrew_loader_looks_like_the_original_program() {
    let start_hbl = |flags, change: &dyn Fn(&mut NpdmFile)| {
        with_loader(|loader| {
            install_hbl(loader, change);
            set_override(loader, OverrideFlags::HBL | flags);
            let info = program_info(loader, SYSTEM).unwrap().0;
            let process = start(loader, SYSTEM).unwrap();
            assert_eq!(process.memory[0], byte(8, 0, 0));
            assert_eq!(process.parameter.program_id, SYSTEM_ID.0);
            assert_eq!(info.program_id, SYSTEM_ID);
            (info, process)
        })
    };
    let none = OverrideFlags::empty();
    let applet = |file: &mut NpdmFile| {
        file.add_capability(APPLET);
        file.acid.flags = AcidFlags::PRODUCTION | AcidFlags::from_bits_retain(1 << 2);
        file.set_address_space(ProcessAddressSpace::BIT_32);
    };
    let (info, process) = start_hbl(none, &applet);
    assert_eq!(info.flags, ProgramInfoFlags::APPLET);
    assert_eq!(info.main_thread_priority, 40);
    let flags = process.parameter.flags;
    assert!(flags.contains(CreateProcessParameterFlag::POOL_PARTITION_APPLET));
    assert!(!flags.contains(CreateProcessParameterFlag::IS_APPLICATION));
    let expected = CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39;
    assert_eq!(flags.address_space(), expected);
    let forced = [&CAPABILITIES[..], &[APPLET, capability(16, 4)]].concat();
    assert_eq!(process.capabilities, forced);

    let application = |file: &mut NpdmFile| file.add_capability(APPLICATION);
    for (address_space, expected) in [
        (
            OverrideFlags::ADDRESS_SPACE_64_BIT_36,
            CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_36,
        ),
        (
            OverrideFlags::ADDRESS_SPACE_32_BIT_NO_RESERVED,
            CreateProcessParameterFlag::ADDRESS_SPACE_32_BIT_NO_RESERVED,
        ),
        (
            OverrideFlags::ADDRESS_SPACE_64_BIT_39,
            CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39,
        ),
    ] {
        let (info, process) = start_hbl(address_space, &application);
        assert_eq!(info.main_thread_priority, 44);
        assert_eq!(info.flags, ProgramInfoFlags::APPLICATION);
        let flags = process.parameter.flags;
        assert_eq!(flags.address_space(), expected);
        assert!(flags.contains(CreateProcessParameterFlag::POOL_PARTITION_SYSTEM));
    }
}

#[test]
fn the_homebrew_loader_always_has_a_document() {
    with_old_loader(|loader| {
        install_hbl(loader, |_| {});
        let key = (StorageId::BUILT_IN_SYSTEM, SYSTEM_ID);
        start(loader, SYSTEM).unwrap();
        assert!(loader.system().paths.lock().html_documents.is_empty());
        set_override(loader, OverrideFlags::HBL);
        start(loader, SYSTEM).unwrap();
        let paths = &loader.system().paths;
        let program = paths.lock().programs[&key];
        assert_eq!(paths.lock().html_documents[&key], program);

        let document = Path::from_static("@User:/document");
        paths.lock().html_documents.insert(key, document);
        start(loader, SYSTEM).unwrap();
        assert_eq!(paths.lock().html_documents[&key], document);

        // It can start without a document, but not without its package.
        paths.lock().html_documents.clear();
        let program = paths.lock().programs.remove(&key).unwrap();
        paths.lock().registered.insert(SYSTEM_ID, program);
        start(loader, SYSTEM).unwrap();
        assert!(paths.lock().html_documents.is_empty());
        loader.system().settings.lock().hbl = None;
        assert_eq!(start(loader, SYSTEM).err(), Some(fs::PATH_NOT_FOUND));
    });
}

#[test]
fn registered_paths_come_first() {
    with_old_loader(|loader| {
        install_system(loader);
        let registered = Path::from_static("@SystemContent:/0100000000001234");
        let paths = &loader.system().paths;
        paths.lock().registered.insert(SYSTEM_ID, registered);
        paths.lock().programs.clear();
        assert_eq!(main_of(loader, SYSTEM), Ok(byte(1, 0, 0)));
        paths.lock().registered.clear();
        assert_eq!(main_of(loader, SYSTEM), Err(lr::PROGRAM_NOT_FOUND));
    });
}

#[test]
#[should_panic(expected = "only consoles for developers")]
fn retail_consoles_have_no_programs_on_a_computer() {
    with_old_loader(|loader| {
        install_system(loader);
        let _ = start(loader, ProgramLocation::new(SYSTEM_ID, StorageId::HOST));
    });
}

#[test]
fn users_can_patch_modules() {
    with_old_loader(|loader| {
        let files = install_system(loader);
        files.add("/subsdk0", module(4));
        let id = |id: u8| {
            let mut module_id = [0; 0x20];
            module_id[0] = id;
            ModuleId(module_id)
        };
        loader.system().settings.lock().patches = vec![(id(4), 0x10, 0xAB), (id(5), 0, 0xCD)];
        let process = start(loader, SYSTEM).unwrap();
        assert_eq!(process.memory[0], byte(1, 0, 0));
        assert_eq!(process.memory[0x6000], byte(4, 0, 0));
        assert_eq!(process.memory[0x6010], 0xAB);
    });
}
