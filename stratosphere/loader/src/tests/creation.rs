// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the kernel gets for a program, and which programs may start.

use ams_fs::CodeVerificationData;
use ams_ldr::{AcidFlags, NpdmFlags0, NpdmFlags1, PoolPartition, ProcessAddressSpace};
use ams_results::{ldr, svc};
use ams_svc::{CreateProcessParameterFlag as Flag, MemoryPermission};
use ams_svc_user::Handle;

use super::files::*;
use super::*;

const APPLICATION_LOCATION: ProgramLocation =
    ProgramLocation::new(APPLICATION_ID, StorageId::BUILT_IN_USER);

/// Starts a system module after `change`, on a version of the system without signatures.
fn start_changed(
    firmware: TargetFirmware,
    options: CreateProcessFlags,
    change: impl FnOnce(&mut NpdmFile),
) -> Result<Process> {
    with_loader(|loader| {
        with_firmware(firmware, || {
            let mut file = NpdmFile::new(SYSTEM_ID);
            change(&mut file);
            loader
                .system()
                .install(SYSTEM, &small_program(file.build()));
            start_with(loader, SYSTEM, options)
        })
    })
}

#[test]
fn a_program_becomes_a_process() {
    let process = with_old_loader(|loader| {
        install_system(loader);
        start(loader, SYSTEM).unwrap()
    });
    let parameter = &process.parameter;
    assert_eq!(&parameter.name, b"A longer na\0");
    assert_eq!((parameter.version, parameter.program_id), (5, SYSTEM_ID.0));
    assert_eq!(parameter.resource_limit, Handle::INVALID);
    assert_eq!(parameter.system_resource_num_pages, 0);
    assert_eq!(process.capabilities, CAPABILITIES);

    let start = parameter.code_address;
    let segment = |index: usize, size: usize| -> Vec<u8> {
        (0..size).map(|offset| byte(1, index, offset)).collect()
    };
    for (index, (offset, size, pages, permission)) in [
        (0, 0x1234, 2, MemoryPermission::READ_EXECUTE),
        (0x2000, 0x800, 1, MemoryPermission::READ),
        (0x3000, 0x100, 3, MemoryPermission::READ_WRITE),
    ]
    .into_iter()
    .enumerate()
    {
        let memory = process.read(start + offset, pages * 0x1000);
        assert_eq!(memory[..size], segment(index, size));
        assert!(memory[size..].iter().all(|&byte| byte == 0));
        let permissions = process.permissions(start + offset, pages * 0x1000);
        assert_eq!(permissions, vec![permission; pages]);
    }
    assert_eq!(parameter.code_num_pages, 6);
}

#[test]
fn descriptions_and_versions_decide_the_flags() {
    let system = PoolPartition::SYSTEM;
    let normal = Flag::IS_64_BIT | Flag::ENABLE_ASLR | Flag::ADDRESS_SPACE_64_BIT_39;
    let partition = |partition: PoolPartition| {
        AcidFlags::from_bits_retain(u32::from(partition.0) << AcidFlags::POOL_PARTITION_SHIFT)
    };
    assert_eq!(
        NpdmFile::new(SYSTEM_ID).acid.flags,
        AcidFlags::PRODUCTION | partition(system)
    );
    let flags = |firmware, options, change: &dyn Fn(&mut NpdmFile)| {
        let process = start_changed(firmware, options, change);
        process.map(|process| process.parameter.flags)
    };
    let (new, none) = (TargetFirmware::V9_2_0, CreateProcessFlags::empty());

    let system = normal | Flag::POOL_PARTITION_SYSTEM;
    assert_eq!(flags(new, none, &|_| {}), Ok(system));
    let debug = flags(new, CreateProcessFlags::ENABLE_JIT_DEBUG, &|_| {});
    assert_eq!(debug, Ok(system | Flag::ENABLE_JIT_DEBUG));
    let no_aslr = flags(new, CreateProcessFlags::DISABLE_ASLR, &|_| {});
    assert_eq!(no_aslr, Ok(system - Flag::ENABLE_ASLR));
    let is_32_bit = |file: &mut NpdmFile| {
        file.npdm.flags0 -= NpdmFlags0::IS_64_BIT_INSTRUCTION;
        file.set_address_space(ProcessAddressSpace::BIT_32);
    };
    let expected = Flag::ENABLE_ASLR | Flag::POOL_PARTITION_SYSTEM;
    assert_eq!(
        flags(new, none, &is_32_bit),
        Ok(expected | Flag::ADDRESS_SPACE_32_BIT)
    );

    // Applets are never in the memory of applications.
    for (kind, value, expected) in [
        (
            None,
            PoolPartition::APPLICATION,
            Flag::POOL_PARTITION_APPLICATION,
        ),
        (
            Some(APPLET),
            PoolPartition::APPLICATION,
            Flag::POOL_PARTITION_APPLET,
        ),
        (
            Some(APPLET),
            PoolPartition::APPLET,
            Flag::POOL_PARTITION_APPLET,
        ),
        (
            Some(APPLET),
            PoolPartition::SYSTEM_NON_SECURE,
            Flag::POOL_PARTITION_SYSTEM_NON_SECURE,
        ),
    ] {
        let change = |file: &mut NpdmFile| {
            file.acid.flags = AcidFlags::PRODUCTION | partition(value);
            if let Some(kind) = kind {
                file.add_capability(kind);
            }
        };
        assert_eq!(flags(new, none, &change), Ok(normal | expected));
        let old = flags(TargetFirmware::V3_0_2, none, &change);
        assert_eq!(old, Ok(normal));
    }
    let unknown = |file: &mut NpdmFile| file.acid.flags |= partition(PoolPartition(7));
    assert_eq!(flags(new, none, &unknown), Err(ldr::INVALID_META));

    let optimize = |file: &mut NpdmFile| {
        file.npdm.flags0 |= NpdmFlags0::OPTIMIZE_MEMORY_ALLOCATION;
    };
    assert_eq!(flags(new, none, &optimize), Ok(system));
    let optimize = |file: &mut NpdmFile| {
        optimize(file);
        file.add_capability(APPLICATION);
    };
    let application = system | Flag::IS_APPLICATION;
    let expected = application | Flag::OPTIMIZE_MEMORY_ALLOCATION;
    assert_eq!(flags(TargetFirmware::V7_0_0, none, &optimize), Ok(expected));
    assert_eq!(
        flags(TargetFirmware::V6_2_0, none, &optimize),
        Ok(application)
    );

    let secure = |file: &mut NpdmFile| {
        file.acid.flags |= AcidFlags::DEPRECATED_USE_SECURE_MEMORY;
    };
    let expected = normal | Flag::DEPRECATED_USE_SECURE_MEMORY;
    assert_eq!(flags(TargetFirmware::V4_0_0, none, &secure), Ok(expected));
    assert_eq!(flags(TargetFirmware::V3_0_2, none, &secure), Ok(normal));

    let others = |file: &mut NpdmFile| {
        file.npdm.flags0 |= NpdmFlags0::DISABLE_DEVICE_ADDRESS_SPACE_MERGE;
        file.npdm.flags0 |= NpdmFlags0::ENABLE_ADDRESS_SANITIZER;
        file.npdm.flags1 |= NpdmFlags1::ENABLE_SHADOW_STACK;
    };
    let expected = system
        | Flag::DISABLE_DEVICE_ADDRESS_SPACE_MERGE
        | Flag::ENABLE_ADDRESS_SANITIZER
        | Flag::ENABLE_SHADOW_STACK;
    assert_eq!(flags(new, none, &others), Ok(expected));
}

#[test]
fn only_large_programs_of_the_user_have_system_resources() {
    let start = |firmware, kind: Option<u32>, address_space, size| {
        let process = start_changed(firmware, CreateProcessFlags::empty(), |file| {
            file.npdm.system_resource_size = size;
            file.set_address_space(address_space);
            if let Some(kind) = kind {
                file.add_capability(kind);
            }
        });
        process.map(|process| process.parameter.system_resource_num_pages)
    };
    let new = TargetFirmware::V9_2_0;
    let large = ProcessAddressSpace::BIT_64_39;
    let max = 0x1FE0_0000;
    for kind in [APPLICATION, APPLET] {
        assert_eq!(start(new, Some(kind), large, 0x20_0000), Ok(0x200));
        assert_eq!(start(new, Some(kind), large, max), Ok(0x1_FE00));
        let result = start(new, Some(kind), large, max + 0x20_0000);
        assert_eq!(result, Err(ldr::INVALID_META));
        let result = start(new, Some(kind), large, 0x1F_F000);
        assert_eq!(result, Err(ldr::INVALID_SIZE));
        let small = ProcessAddressSpace::BIT_32;
        let result = start(new, Some(kind), small, 0x20_0000);
        assert_eq!(result, Err(ldr::INVALID_META));
    }
    assert_eq!(start(new, None, large, 0x20_0000), Err(ldr::INVALID_META));
    assert_eq!(start(TargetFirmware::V2_3_0, None, large, 0x1000), Ok(0));
}

/// Starts an application on a new version, after `change`.
fn start_application(change: impl FnOnce(&Loader<Console>, &mut Content)) -> Result<Process> {
    with_loader(|loader| {
        let mut content = small_program(APPLICATION_NPDM.clone());
        content.verification_data = *VERIFICATION_DATA;
        change(loader, &mut content);
        loader.system().install(APPLICATION_LOCATION, &content);
        start(loader, APPLICATION_LOCATION)
    })
}

/// Changes one byte of the description.
fn damage(content: &Content, place: usize) {
    let mut npdm = content.files.get("/main.npdm").unwrap();
    npdm[place] ^= 1;
    content.files.add("/main.npdm", npdm);
}

const KEY_GENERATION: usize = 4;
const SIGNATURE: usize = 0x80;
const PRODUCTION_FLAG: usize = SIGNATURE + 0x20C;

#[test]
fn programs_need_both_signatures() {
    let process = start_application(|_, _| {}).unwrap();
    assert!(process.parameter.flags.contains(Flag::IS_APPLICATION));

    for place in [SIGNATURE + 9, SIGNATURE + 0x108, SIGNATURE + 0x241] {
        let result = start_application(|_, content| damage(content, place));
        assert_eq!(
            result.err(),
            Some(ldr::INVALID_ACID_SIGNATURE),
            "{place:#x}"
        );
    }
    // The second key is missing, and there is no third one.
    for (bit, error) in [(1, ldr::INVALID_ACID_SIGNATURE), (2, ldr::INVALID_META)] {
        let result = start_application(|_, content| {
            let mut npdm = content.files.get("/main.npdm").unwrap();
            npdm[KEY_GENERATION] ^= bit;
            content.files.add("/main.npdm", npdm);
        });
        assert_eq!(result.err(), Some(error));
    }

    let error = Some(ldr::INVALID_NCA_SIGNATURE);
    let wrong_content =
        start_application(|_, content| content.verification_data.target_hash[0] ^= 1);
    assert_eq!(wrong_content.err(), error);
    let no_data = |_: &Loader<Console>, content: &mut Content| {
        content.verification_data = CodeVerificationData::default();
    };
    assert_eq!(start_application(no_data).err(), error);

    let old = start_application(|_, content| {
        set_target_firmware(TargetFirmware::V9_2_0);
        content.verification_data = CodeVerificationData::default();
        damage(content, SIGNATURE);
    });
    assert!(old.is_ok());
}

#[test]
fn consoles_for_developers_have_other_rules() {
    let development = |loader: &Loader<Console>, content: &Content| {
        loader.system().settings.lock().is_development = true;
        // There the second key is the one that exists.
        let mut npdm = content.files.get("/main.npdm").unwrap();
        npdm[KEY_GENERATION] = 1;
        content.files.add("/main.npdm", npdm);
    };
    assert!(start_application(|loader, content| development(loader, content)).is_ok());
    let no_data = start_application(|loader, content| {
        development(loader, content);
        content.verification_data = CodeVerificationData::default();
    });
    assert_eq!(no_data.err(), Some(ldr::INVALID_NCA_SIGNATURE));

    let approve = |file: &mut NpdmFile| file.acid.flags |= AcidFlags::UNQUALIFIED_APPROVAL;
    let mut approved = NpdmFile::new(APPLICATION_ID);
    approved.add_capability(APPLICATION);
    approve(&mut approved);
    let approved = approved.build_signed();
    for (is_development, has_data) in [(true, false), (true, true), (false, false)] {
        let result = start_application(|loader, content| {
            content.files.add("/main.npdm", approved.clone());
            content.verification_data = CodeVerificationData::default();
            content.verification_data.set_has_data(has_data);
            if is_development {
                development(loader, content);
            }
        });
        let error = (!is_development || has_data).then_some(ldr::INVALID_NCA_SIGNATURE);
        assert_eq!(result.err(), error);
    }

    // Only these consoles can do without signatures.
    for is_development in [true, false] {
        let result = start_application(|loader, content| {
            damage(content, SIGNATURE);
            if is_development {
                development(loader, content);
            }
            loader.set_enabled_program_verification(false).unwrap();
        });
        let error = (!is_development).then_some(ldr::INVALID_ACID_SIGNATURE);
        assert_eq!(result.err(), error);
    }
    let not_for_production = |is_development| {
        start_application(|loader, content| {
            damage(content, PRODUCTION_FLAG);
            if is_development {
                development(loader, content);
                loader.set_enabled_program_verification(false).unwrap();
            }
        })
    };
    assert_eq!(not_for_production(false).err(), Some(ldr::INVALID_META));
    assert!(not_for_production(true).is_ok());
}

#[test]
fn errors_go_back_to_the_process_manager() {
    with_old_loader(|loader| {
        let create = |pin, attributes| {
            loader
                .create_process(
                    pin,
                    CreateProcessFlags::empty(),
                    CopyHandle(None),
                    attributes,
                )
                .err()
        };
        let attributes = ProgramAttributes::default();
        assert_eq!(create(ams_ldr::PinId(1), attributes), Some(ldr::NOT_PINNED));
        assert_eq!(
            loader.unpin_program(ams_ldr::PinId(1)),
            Err(ldr::NOT_PINNED)
        );

        let missing = Some(ams_results::lr::PROGRAM_NOT_FOUND);
        assert_eq!(program_info(loader, SYSTEM).err(), missing);
        let pin = loader.pin_program(SYSTEM).unwrap();
        assert_eq!(create(pin, attributes), missing);

        let files = install_system(loader);
        let others = ProgramAttributes {
            platform: ams_ncm_types::ContentMetaPlatform(1),
            ..attributes
        };
        assert_eq!(create(pin, others), Some(ldr::INVALID_PROGRAM_ATTRIBUTES));
        let info = loader.program_info(SYSTEM, others);
        assert_eq!(info.err(), Some(ldr::INVALID_PROGRAM_ATTRIBUTES));

        let error = Some(svc::INVALID_CURRENT_MEMORY);
        loader.system().settings.lock().permission_error = error;
        assert_eq!(create(pin, attributes), error);
        assert_eq!(create(pin, attributes), None);

        // The information about the program is read once.
        files.add("/main.npdm", b"nothing");
        assert_eq!(create(pin, attributes), None);
        let info = program_info(loader, SYSTEM);
        assert_eq!(info.err(), Some(ldr::INVALID_META));
        assert_eq!(create(pin, attributes), Some(ldr::INVALID_META));

        let mut pins: Vec<_> = (1..0x40)
            .map(|_| loader.pin_program(SYSTEM).unwrap())
            .collect();
        assert_eq!(loader.pin_program(SYSTEM), Err(ldr::MAX_PROCESS));
        loader.unpin_program(pins.pop().unwrap()).unwrap();
        let last = loader.pin_program(SYSTEM).unwrap();
        assert!(!pins.contains(&last) && last != pin);
    });
}
