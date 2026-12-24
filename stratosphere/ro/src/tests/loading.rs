// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The checks of lists and modules.

use ams_common::TargetFirmware;
use ams_os::set_target_firmware;
use ams_results::{Error, Result, os, ro, svc};
use ams_ro::{ModuleId, NroFlags, NrrKind};
use ams_svc::MemoryPermission;

use super::console::*;
use super::*;

const BSS_SIZE: u64 = (BSS * PAGE) as u64;

fn load(modules: &Modules, file: &[u8]) -> Result<u64> {
    modules.system().write(FILE, file);
    let file = (FILE, file.len() as u64);
    modules.load_module(PROCESS, file, (VARIABLES, BSS_SIZE))
}

fn allow(modules: &Modules, files: &[&[u8]]) {
    let hashes: Vec<_> = files.iter().map(|file| hash(file)).collect();
    register(modules, &unsigned_list(&hashes, |_| {})).unwrap();
}

/// Loads a module that is in a list.
fn load_allowed(file: &[u8]) -> Result<u64> {
    load_allowed_on(TargetFirmware::CURRENT, file)
}

fn load_allowed_on(firmware: TargetFirmware, file: &[u8]) -> Result<u64> {
    with_eased(|modules| {
        set_target_firmware(firmware);
        allow(modules, &[file]);
        let result = load(modules, file);
        set_target_firmware(TargetFirmware::CURRENT);
        assert_eq!(
            modules.system().code_count(),
            1 + usize::from(result.is_ok())
        );
        result
    })
}

#[test]
fn modules_get_permissions_for_each_part() {
    const X: MemoryPermission = MemoryPermission::READ_EXECUTE;
    const R: MemoryPermission = MemoryPermission::READ;
    const W: MemoryPermission = MemoryPermission::READ_WRITE;

    with_eased(|modules| {
        let console = modules.system();
        let first = module(1);
        let mut second = module(2);
        change_header(&mut second, |header| {
            header.flags = NroFlags::ALIGNED_HEADER;
            header.bss_size = 0;
        });
        allow(modules, &[&first, &second]);

        let address = load(modules, &first).unwrap();
        assert_eq!(console.permissions(address), [X, X, X, R, W, W, W, W]);
        assert!(console.read(FILE, first.len()) == first);
        // The memory is not normal memory any more.
        let used = (FILE, second.len() as u64);
        let result = modules.load_module(PROCESS, used, (0, 0));
        assert_eq!(result, Err(os::INVALID_PROCESS_MEMORY));

        console.write(HEAP, &second);
        let file = (HEAP, second.len() as u64);
        let other = modules.load_module(PROCESS, file, (0, 0)).unwrap();
        assert_eq!(console.permissions(other), [R, X, X, R, W, W]);

        assert_eq!(
            modules.unload_module(PROCESS, other + 1),
            Err(ro::INVALID_ADDRESS)
        );
        assert_eq!(modules.unload_module(PROCESS, FILE), Err(ro::NOT_LOADED));
        for address in [other, address] {
            assert_eq!(modules.unload_module(PROCESS, address), Ok(()));
            assert_eq!(modules.unload_module(PROCESS, address), Err(ro::NOT_LOADED));
        }
        assert_eq!(
            modules.unregister_list(PROCESS, LIST + 1),
            Err(ro::INVALID_ADDRESS)
        );
        assert_eq!(
            modules.unregister_list(PROCESS, FILE),
            Err(ro::NOT_REGISTERED)
        );
        assert_eq!(modules.unregister_list(PROCESS, LIST), Ok(()));
        assert!(console.is_heap_free());
    });
}

#[test]
fn only_modules_in_a_list_load() {
    with_eased(|modules| {
        let files: Vec<_> = (0..10).map(module).collect();
        let files: Vec<_> = files.iter().map(|file| &file[..]).collect();
        assert_eq!(load(modules, &module(3)), Err(ro::NOT_AUTHORIZED));
        allow(modules, &files);
        assert_eq!(load(modules, &module(10)), Err(ro::NOT_AUTHORIZED));
        let mut changed = module(3);
        *changed.last_mut().unwrap() ^= 1;
        assert_eq!(load(modules, &changed), Err(ro::NOT_AUTHORIZED));
        load(modules, &module(3)).unwrap();

        // The same module cannot be there twice, even with another content.
        modules.system().write(HEAP, &module(3));
        let file = (HEAP, changed.len() as u64);
        let variables = (VARIABLES + BSS_SIZE, BSS_SIZE);
        let result = modules.load_module(PROCESS, file, variables);
        assert_eq!(result, Err(ro::ALREADY_LOADED));

        // Lists are not necessary for modules that are there already.
        modules.unregister_list(PROCESS, LIST).unwrap();
        modules.system().write(HEAP, &module(4));
        let result = modules.load_module(PROCESS, file, variables);
        assert_eq!(result, Err(ro::NOT_AUTHORIZED));
    });
}

#[test]
fn patches_come_after_the_checks() {
    with_eased(|modules| {
        let mut id = ModuleId::default();
        id.0[0] = 7;
        modules.system().patches.lock().push((id, 0x1234, 0x99));
        let mut file = module(7);
        allow(modules, &[&file]);
        load(modules, &file).unwrap();
        file[0x1234] = 0x99;
        assert!(modules.system().read(FILE, file.len()) == file);
    });
}

type HeaderChange = fn(&mut ams_ro::NroHeader, u32);

#[test]
fn damaged_headers_do_not_load() {
    let page = PAGE as u32;
    let changes: [(HeaderChange, Error); 13] = [
        (|header, _| header.magic = *b"NRO1", ro::INVALID_NRO),
        (|header, _| header.text_size -= 1, ro::INVALID_NRO),
        (|header, _| header.ro_size += 0x800, ro::INVALID_NRO),
        (|header, _| header.rw_size += 0x10, ro::INVALID_NRO),
        (|header, _| header.bss_size += 0x10, ro::INVALID_NRO),
        (|header, page| header.size += page, ro::INVALID_NRO),
        (|header, page| header.bss_size += page, ro::INVALID_BSS_SIZE),
        (|header, page| header.text_offset = page, ro::INVALID_NRO),
        (|header, page| header.text_size += page, ro::INVALID_NRO),
        (|header, page| header.ro_offset += page, ro::INVALID_NRO),
        (|header, page| header.rw_offset -= page, ro::INVALID_NRO),
        (|header, page| header.rw_size -= page, ro::INVALID_NRO),
        (|header, _| header.rw_offset = 0xFFFF_F000, ro::INVALID_NRO),
    ];
    for (index, (change, error)) in changes.into_iter().enumerate() {
        let mut file = module(1);
        change_header(&mut file, |header| change(header, page));
        assert_eq!(load_allowed(&file), Err(error), "change {index}");
    }

    let mut file = module(1);
    change_header(&mut file, |header| header.bss_size += page);
    let result = load_allowed_on(TargetFirmware::V22_0_0, &file);
    assert_eq!(result, Err(ro::INVALID_NRO));
}

#[test]
fn compressed_modules_get_decompressed() {
    let original = module(1);
    let file = compress(&original, |_, _| {});
    assert!(file.len() < original.len());
    with_eased(|modules| {
        let console = modules.system();
        allow(modules, &[&file]);
        // The variables also have what does not fit into the memory of the file.
        let bss_size = original.len() - file.len() + BSS * PAGE;
        console.write(FILE, &file);
        console.write(VARIABLES, &vec![0xEE; bss_size]);
        let regions = [(FILE, file.len() as u64), (VARIABLES, bss_size as u64)];
        let address = modules
            .load_module(PROCESS, regions[0], regions[1])
            .unwrap();
        assert_eq!(console.permissions(address).len(), TEXT + RO + RW + BSS);

        let mut memory = console.read(FILE, file.len());
        memory.extend(console.read(VARIABLES, bss_size));
        // The end of the first page is where the decompression starts.
        assert!(memory[..0xC00] == file[..0xC00]);
        assert_eq!(memory[0xC00..PAGE], [0; 0x400]);
        assert!(memory[PAGE..original.len()] == original[PAGE..]);
        assert!(memory[original.len()..].iter().all(|&byte| byte == 0));

        // The code never was readable, so it does not stay in the memory of the process.
        modules.unload_module(PROCESS, address).unwrap();
        let memory = [
            console.read(FILE, file.len()),
            console.read(VARIABLES, bss_size),
        ]
        .concat();
        assert!(memory[PAGE..TEXT * PAGE].iter().all(|&byte| byte == 0));
        assert!(memory[TEXT * PAGE..original.len()] == original[TEXT * PAGE..]);
    });
}

#[test]
fn damaged_compressed_modules_do_not_load() {
    type Change = fn(&mut ams_ro::NroHeader, &mut ams_ro::AdditionalNroHeader);
    let original = module(1);
    let load = |file: &[u8], bss_size: usize| {
        with_eased(|modules| {
            let console = modules.system();
            allow(modules, &[file]);
            console.write(FILE, file);
            let regions = [(FILE, file.len() as u64), (VARIABLES, bss_size as u64)];
            let result = modules.load_module(PROCESS, regions[0], regions[1]);
            assert_eq!(console.code_count(), 1);
            result
        })
    };
    let changes: [Change; 9] = [
        |header, _| header.flags = NroFlags::COMPRESS,
        |header, _| header.additional_header_offset = 0,
        |_, additional| additional.magic = *b"NRO0",
        |_, additional| additional.hash_size = 0x10,
        |_, additional| additional.hash_offset = 0x60,
        |_, additional| additional.compressed_size = 0xFFF,
        |_, additional| additional.compressed_size += PAGE as u32,
        |_, additional| additional.compressed_size = PAGE as u32,
        |_, additional| additional.hash[3] ^= 1,
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let file = compress(&original, change);
        let bss_size = original.len() - file.len() + BSS * PAGE;
        let result = load(&file, bss_size);
        assert_eq!(result, Err(ro::INVALID_NRO), "change {index}");
        assert_eq!(load(&file, bss_size + PAGE), Err(ro::INVALID_BSS_SIZE));
    }

    // The frame has less than the header promises.
    let file = compress(&original, |header, _| {
        header.rw_size += PAGE as u32;
        header.bss_size -= PAGE as u32;
    });
    let bss_size = original.len() - file.len() + BSS * PAGE;
    assert_eq!(load(&file, bss_size), Err(ro::INVALID_NRO));
}

#[test]
fn lists_need_both_signatures() {
    with_modules(|modules| {
        let good = list(&[[1; 0x20]]);
        for offset in [0, 0x4] {
            let mut list = good.clone();
            list[offset] ^= 1;
            let error = [ro::INVALID_NRR, ro::NOT_AUTHORIZED][offset / 4];
            assert_eq!(register(modules, &list), Err(error));
        }
        // The certified area, its signature, the list and its signature.
        for offset in [
            0x18, 0x20, 0x40, 0x130, 0x22F, 0x230, 0x32F, 0x334, 0x360, 0xFFF,
        ] {
            let mut list = good.clone();
            list[offset] ^= 1;
            assert_eq!(
                register(modules, &list),
                Err(ro::NOT_AUTHORIZED),
                "{offset:#x}"
            );
        }
        assert_eq!(modules.system().code_count(), 0);
        assert_eq!(register(modules, &good), Ok(()));
    });
}

#[test]
fn lists_are_for_one_program_and_kind() {
    with_modules(|modules| {
        let list = |change: fn(&mut NrrHeader)| list_with(&[], change);
        let wrong_program = list(|header| header.program_id.0 += 1);
        assert_eq!(register(modules, &wrong_program), Err(ro::INVALID_NRR));
        let not_certified = list(|header| header.program_id.0 ^= 1 << 40);
        assert_eq!(register(modules, &not_certified), Err(ro::NOT_AUTHORIZED));
        let wrong_size = list(|header| header.size += PAGE as u32);
        assert_eq!(register(modules, &wrong_size), Err(ro::INVALID_SIZE));

        let plugin = list(|header| header.kind = NrrKind::JIT_PLUGIN);
        assert_eq!(register(modules, &plugin), Err(ro::INVALID_NRR_KIND));
        let size = plugin.len() as u64;
        let register_as = |kind| modules.register_list(PROCESS, None, LIST, size, kind);
        assert_eq!(register_as(Some(NrrKind::JIT_PLUGIN)), Ok(()));
        modules.unregister_list(PROCESS, LIST).unwrap();
        assert_eq!(register_as(None), Ok(()));
        modules.unregister_list(PROCESS, LIST).unwrap();
        set_target_firmware(TargetFirmware::V6_2_0);
        assert_eq!(register_as(Some(NrrKind::USER)), Ok(()));
        set_target_firmware(TargetFirmware::CURRENT);
    });
}

#[test]
fn each_console_has_its_own_keys() {
    with_modules(|modules| {
        let second = list_with(&[], |header| header.key_generation = 1);
        let third = list_with(&[], |header| header.key_generation = 2);
        // The first key is only there for retail consoles, the second one only for others.
        assert_eq!(register(modules, &second), Err(ro::NOT_AUTHORIZED));
        modules.system().is_development.store(true, Relaxed);
        assert_eq!(register(modules, &list(&[])), Err(ro::NOT_AUTHORIZED));
        assert_eq!(register(modules, &third), Err(ro::NOT_AUTHORIZED));
        set_target_firmware(TargetFirmware::V9_0_1);
        assert_eq!(register(modules, &second), Err(ro::NOT_AUTHORIZED));
        set_target_firmware(TargetFirmware::V9_1_0);
        assert_eq!(register(modules, &second), Ok(()));
        set_target_firmware(TargetFirmware::CURRENT);
    });
}

#[test]
fn an_eased_console_needs_no_signatures() {
    with_eased(|modules| {
        let file = module(1);
        let unsigned = unsigned_list(&[hash(&file)], |header| {
            header.kind = NrrKind::JIT_PLUGIN;
            header.program_id.0 = 1;
        });
        let mut other_generation = unsigned.clone();
        other_generation[4] = 2;
        assert_eq!(
            register(modules, &other_generation),
            Err(ro::NOT_AUTHORIZED)
        );
        assert_eq!(register(modules, &unsigned), Ok(()));
        // The hashes still count.
        assert_eq!(load(modules, &module(2)), Err(ro::NOT_AUTHORIZED));
        load(modules, &file).unwrap();
    });
}

#[test]
fn wrong_places_of_hashes_allow_nothing() {
    with_eased(|modules| {
        let file = module(1);
        for (offset, count) in [
            (0, 1),
            (0x32F, 1),
            (0x351, 1),
            (0x1000, 1),
            (0xFFFF_FFFF, 1),
            (0x350, 0),
            (0x350, 0x66),
            (0x350, 0xFFFF_FFFF),
        ] {
            let list = unsigned_list(&[hash(&file)], |header| {
                header.hashes_offset = offset;
                header.hash_count = count;
            });
            assert_eq!(register(modules, &list), Ok(()));
            assert_eq!(load(modules, &file), Err(ro::NOT_AUTHORIZED));
            modules.unregister_list(PROCESS, LIST).unwrap();
        }
    });
}

#[test]
fn ranges_must_have_whole_pages() {
    with_eased(|modules| {
        let page = PAGE as u64;
        let list = |address, size| modules.register_list(PROCESS, None, address, size, None);
        let load = |file, bss| modules.load_module(PROCESS, file, bss);
        for (address, size, error) in [
            (LIST + 1, page, ro::INVALID_ADDRESS),
            (LIST, 0, ro::INVALID_SIZE),
            (LIST, page + 1, ro::INVALID_SIZE),
            (page.wrapping_neg(), page, ro::INVALID_SIZE),
        ] {
            assert_eq!(list(address, size), Err(error));
            assert_eq!(load((address, size), (0, 0)), Err(error));
            if size > 0 {
                assert_eq!(load((FILE, page), (address, size)), Err(error));
            }
        }
        let half = 1 << 63;
        assert_eq!(load((0, half), (0, half)), Err(ro::INVALID_SIZE));
        assert_eq!(
            modules.unregister_list(PROCESS, LIST),
            Err(ro::NOT_REGISTERED)
        );
    });
}

#[test]
fn errors_of_the_kernel_leave_nothing_behind() {
    with_eased(|modules| {
        let console = modules.system();
        let file = module(1);
        let list = unsigned_list(&[hash(&file)], |_| {});
        for has_addresses in &console.has_addresses {
            has_addresses.store(false, Relaxed);
            assert_eq!(register(modules, &list), Err(ro::OUT_OF_ADDRESS_SPACE));
            assert!(console.is_heap_free());
            has_addresses.store(true, Relaxed);
        }
        register(modules, &list).unwrap();
        for has_addresses in &console.has_addresses {
            has_addresses.store(false, Relaxed);
            assert_eq!(load(modules, &file), Err(ro::OUT_OF_ADDRESS_SPACE));
            has_addresses.store(true, Relaxed);
        }
        *console.permission_error.lock() = Some(svc::OUT_OF_RESOURCE);
        assert_eq!(load(modules, &file), Err(svc::OUT_OF_RESOURCE));
        assert_eq!(console.code_count(), 1);
        load(modules, &file).unwrap();
    });
}

#[test]
fn a_process_has_places_for_64_lists_and_modules() {
    with_eased(|modules| {
        let console = modules.system();
        let ids = 0..64_u8;
        let files: Vec<_> = (0..=64).map(module).collect();
        let hashes: Vec<_> = files.iter().map(|file| hash(file)).collect();
        let list = unsigned_list(&hashes, |_| {});
        let lists = |id: u8| LIST + u64::from(id) * PAGE as u64;
        let register = |id| {
            console.write(lists(id), &list);
            modules.register_list(PROCESS, None, lists(id), list.len() as u64, None)
        };
        assert_eq!(list.len(), PAGE);
        for id in ids.clone() {
            register(id).unwrap();
        }
        assert_eq!(register(64), Err(ro::TOO_MANY_NRR));

        let size = files[0].len() as u64;
        let load = |id: u8| {
            let address = VARIABLES + BSS_SIZE + u64::from(id) * (size + BSS_SIZE);
            console.write(address, &files[usize::from(id)]);
            modules.load_module(PROCESS, (address, size), (address + size, BSS_SIZE))
        };
        let addresses: Vec<_> = ids.map(|id| load(id).unwrap()).collect();
        assert_eq!(load(64), Err(ro::TOO_MANY_NRO));
        modules.unload_module(PROCESS, addresses[5]).unwrap();
        modules.unregister_list(PROCESS, lists(5)).unwrap();
        load(64).unwrap();
        register(64).unwrap();

        // Only the lists go back to the process. It has ended anyway.
        modules.unregister_process(PROCESS);
        assert_eq!(console.code_count(), 64);
    });
}
