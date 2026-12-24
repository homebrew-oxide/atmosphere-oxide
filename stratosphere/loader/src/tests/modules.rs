// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Which modules can be together, and where they are.

use ams_ldr::{AcidFlags, NsoFlags, NsoHeader, ProcessAddressSpace, Segment};
use ams_results::{ldr, svc};
use ams_svc::MemoryPermission;

use super::files::byte;
use super::*;

const PAGE: usize = ams_os::MEMORY_PAGE_SIZE;

/// Starts a program with small modules in these files. `change` gets each of them.
fn start_modules(
    names: &[&str],
    acid_flags: AcidFlags,
    change: impl Fn(&str, &mut NsoFile),
) -> Result<Process> {
    with_old_loader(|loader| {
        let mut npdm = NpdmFile::new(SYSTEM_ID);
        npdm.acid.flags |= acid_flags;
        let content = Content::default();
        content.files.add("/main.npdm", npdm.build());
        let browser_id = ProgramId(0x0100_0000_0000_085D);
        let browser = Content::default();
        let browser_npdm = NpdmFile::new(browser_id).build();
        browser.files.add("/main.npdm", browser_npdm);
        for (index, name) in names.iter().enumerate() {
            let sizes = [0x100, 0x100, 0x100];
            let mut file = NsoFile::new(index as u8 + 1, sizes, 0, Compression::None);
            change(name, &mut file);
            let content = if name.starts_with("wkc") {
                &browser
            } else {
                &content
            };
            content.files.add(&format!("/{name}"), file.build());
        }
        loader.system().install(SYSTEM, &content);
        let location = ProgramLocation::new(browser_id, StorageId::BUILT_IN_SYSTEM);
        loader.system().install(location, &browser);
        start(loader, SYSTEM)
    })
}

/// Returns the first byte of each module in memory.
fn modules_of(process: &Process) -> Vec<u8> {
    process
        .memory
        .chunks(3 * PAGE)
        .map(|module| module[0])
        .collect()
}

#[test]
fn some_modules_cannot_be_together() {
    let none = AcidFlags::empty();
    let browser = AcidFlags::LOAD_BROWSER_CORE_DLL;
    let cases: &[(&[&str], AcidFlags, bool)] = &[
        (&["main"], none, true),
        (&["rtld", "main"], none, true),
        (&["rtld", "main", "subsdk0", "subsdk9", "sdk"], none, true),
        (&["main", "subsdk3"], none, true),
        (&[], none, false),
        (&["rtld", "sdk"], none, false),
        (&["main", "sdk"], none, false),
        (&["main"], browser, true),
        (&["main", "wkc0", "wkc9"], browser, true),
        (&["rtld", "main"], browser, false),
        (&["main", "subsdk0"], browser, false),
    ];
    for &(names, flags, is_valid) in cases {
        let result = start_modules(names, flags, |_, _| {});
        match is_valid {
            true => {
                let first_bytes: Vec<_> =
                    (1..=names.len()).map(|id| byte(id as u8, 0, 0)).collect();
                assert_eq!(modules_of(&result.unwrap()), first_bytes, "{names:?}");
            }
            false => assert_eq!(result.err(), Some(ldr::INVALID_NSO), "{names:?}"),
        }
    }
    // Without the flag nobody looks for the modules of the browser.
    let process = start_modules(&["main", "wkc0"], none, |_, _| {}).unwrap();
    assert_eq!(modules_of(&process).len(), 1);
}

#[test]
fn headers_with_wrong_values_are_refused() {
    let changes: [fn(&mut NsoHeader); 9] = [
        |header| header.flags |= NsoFlags::PREVENT_CODE_READS,
        |header| header.flags |= NsoFlags::USE_ZBIC_COMPRESSION,
        |header| header.segments[0].destination_offset = 0x1000,
        |header| header.segments[0].size = 0x1001,
        |header| header.segments[1].destination_offset = 0x1001,
        |header| header.segments[1].size = 0x1001,
        |header| header.segments[2].destination_offset = 0x2800,
        |header| header.segments[2].destination_offset = 0x1000,
        |header| header.segments[1].size = u32::MAX,
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let result = start_modules(&["main"], AcidFlags::empty(), |_, file| {
            change(&mut file.header)
        });
        assert_eq!(result.err(), Some(ldr::INVALID_NSO), "change {index}");
    }
    let mut empty = NsoFile::new(1, [0; 3], 0, Compression::None);
    empty.header.segments[1].destination_offset = 0;
    empty.header.segments[2].destination_offset = 0;
    let result = start_modules(&["main"], AcidFlags::empty(), |_, file| {
        *file = empty.clone()
    });
    assert_eq!(result.err(), Some(ldr::INVALID_NSO));
}

/// Returns the contents that a module has in memory.
fn expected_memory(id: u8, sizes: [usize; 3], bss_size: usize) -> Vec<u8> {
    let mut memory = Vec::new();
    for (index, size) in sizes.into_iter().enumerate() {
        memory.resize(memory.len().next_multiple_of(PAGE), 0);
        memory.extend((0..size).map(|offset| byte(id, index, offset)));
    }
    memory.resize((memory.len() + bss_size).next_multiple_of(PAGE), 0);
    memory
}

#[test]
fn all_compressions_give_the_same_memory() {
    const SIZES: [usize; 3] = [0x2_1234, 0x4800, 0x100];
    let small = expected_memory(1, [0x100; 3], 0);
    let main = expected_memory(9, SIZES, 0x5000);
    for compression in [Compression::None, Compression::Lz4, Compression::Zbic] {
        let change = |name: &str, file: &mut NsoFile| {
            if name == "main" {
                *file = NsoFile::new(9, SIZES, 0x5000, compression);
            }
        };
        let process = start_modules(&["rtld", "main", "sdk"], AcidFlags::empty(), change).unwrap();
        let sdk = expected_memory(3, [0x100; 3], 0);
        assert!(
            process.memory == [&small[..], &main, &sdk].concat(),
            "{compression:?}"
        );
        let [text, read_only, read_write] = [0x22, 5, 6];
        let permissions = [
            vec![MemoryPermission::READ_EXECUTE; text],
            vec![MemoryPermission::READ; read_only],
            vec![MemoryPermission::READ_WRITE; read_write],
        ];
        let start = small.len() / PAGE;
        let count = text + read_only + read_write;
        assert_eq!(process.permissions[start..][..count], permissions.concat());
    }
}

#[test]
fn damaged_modules_are_refused() {
    for compression in [Compression::None, Compression::Lz4, Compression::Zbic] {
        let start = |change: &dyn Fn(&mut NsoFile)| {
            let change = |name: &str, file: &mut NsoFile| {
                if name == "main" {
                    *file = NsoFile::new(2, [0x2000, 0x800, 0x900], 0x2000, compression);
                    change(file);
                }
            };
            start_modules(&["rtld", "main", "sdk"], AcidFlags::empty(), change)
        };
        assert!(start(&|_| {}).is_ok());
        let error = Some(ldr::INVALID_NSO);
        for segment in 0..Segment::COUNT {
            let wrong_hash = |file: &mut NsoFile| file.header.segment_hashes[segment][0] ^= 1;
            assert_eq!(start(&wrong_hash).err(), error);
            let ignored_hash = |file: &mut NsoFile| {
                wrong_hash(file);
                file.header.flags -= NsoFlags::from_bits_retain(8 << segment);
            };
            assert!(start(&ignored_hash).is_ok());
            let too_large = |file: &mut NsoFile| {
                file.header.compressed_sizes[segment] = file.header.segments[segment].size + 1;
                file.header.flags |= NsoFlags::from_bits_retain(1 << segment);
            };
            assert_eq!(start(&too_large).err(), error);
        }
        let truncated = |file: &mut NsoFile| {
            file.data.pop();
        };
        assert_eq!(start(&truncated).err(), error);
        let changed = |file: &mut NsoFile| {
            for byte in file.data.iter_mut().step_by(7) {
                *byte ^= 0x81;
            }
        };
        assert_eq!(start(&changed).err(), error);
    }
}

#[test]
fn a_module_needs_a_whole_header() {
    with_old_loader(|loader| {
        let files = install_system(loader);
        files.add("/subsdk0", [0; size_of::<NsoHeader>() - 1]);
        assert_eq!(start(loader, SYSTEM).err(), Some(ldr::INVALID_NSO));
    });
}

/// Starts a program that has two modules with 3 and 7 pages.
fn start_in(
    address_space: ProcessAddressSpace,
    random: u64,
    flags: CreateProcessFlags,
    arguments: &[u8],
) -> Result<Process> {
    with_old_loader(|loader| {
        let mut npdm = NpdmFile::new(SYSTEM_ID);
        npdm.set_address_space(address_space);
        let content = Content::default();
        let main = NsoFile::new(2, [0x3000, 0x1000, 0x1000], 0x2000, Compression::None);
        let rtld = NsoFile::new(1, [0x100, 0x100, 0x100], 0, Compression::None);
        content
            .files
            .add("/main.npdm", npdm.build())
            .add("/main", main.build())
            .add("/rtld", rtld.build());
        loader.system().install(SYSTEM, &content);
        loader.system().settings.lock().random = random;
        if !arguments.is_empty() {
            loader.set_arguments(SYSTEM_ID, arguments).unwrap();
        }
        start_with(loader, SYSTEM, flags)
    })
}

#[test]
fn modules_follow_each_other_in_the_right_address_space() {
    const GIB: u64 = 1 << 30;
    let small_32 = (0x20_0000, GIB);
    for (address_space, (start, end)) in [
        (ProcessAddressSpace::BIT_32, small_32),
        (ProcessAddressSpace::BIT_32_NO_RESERVED, small_32),
        (ProcessAddressSpace::BIT_64_36, (0x800_0000, 2 * GIB)),
        (ProcessAddressSpace::BIT_64_39, (0x800_0000, 512 * GIB)),
        (ProcessAddressSpace::BIT_64_42, (0x800_0000, 4096 * GIB)),
    ] {
        let start_in = |random, flags| {
            let process = start_in(address_space, random, flags, b"").unwrap();
            assert_eq!(process.parameter.code_num_pages, 10);
            assert_eq!(process.memory[0], byte(1, 0, 0));
            assert_eq!(process.memory[3 * PAGE], byte(2, 0, 0));
            process.parameter.code_address
        };
        let (none, no_aslr) = (
            CreateProcessFlags::empty(),
            CreateProcessFlags::DISABLE_ASLR,
        );
        assert_eq!(start_in(0, none), start);
        assert_eq!(start_in(3, none), start + 0x60_0000);
        assert_eq!(start_in(u64::MAX, none), end - 0x20_0000);
        assert_eq!(start_in(3, no_aslr), start);
    }
    let result = start_in(ProcessAddressSpace(5), 0, CreateProcessFlags::empty(), b"");
    assert_eq!(result.err(), Some(ldr::INVALID_META));
}

#[test]
fn arguments_are_behind_the_first_module() {
    let flags = CreateProcessFlags::empty();
    let process = start_in(ProcessAddressSpace::BIT_64_39, 0, flags, &[7; 0x800]).unwrap();
    let start = process.parameter.code_address;
    // The header, twice the arguments and a buffer, in whole pages.
    let size = 0xA000;
    assert_eq!(process.memory.len(), 0xA000 + size);
    assert_eq!(process.memory[0], byte(1, 0, 0));
    assert_eq!(process.memory[0x3000 + size], byte(2, 0, 0));
    let arguments = process.read(start + 0x3000, size);
    assert_eq!(arguments[..4], (size as u32).to_le_bytes());
    assert_eq!(arguments[4..8], 0x800_u32.to_le_bytes());
    assert_eq!(arguments[8..0x20], [0; 0x18]);
    assert_eq!(arguments[0x20..0x820], [7; 0x800]);
    assert!(arguments[0x820..].iter().all(|&byte| byte == 0));
    let permissions = process.permissions(start + 0x3000, size);
    assert_eq!(permissions, [MemoryPermission::READ_WRITE; 10]);
}

#[test]
fn programs_that_are_too_large_are_refused() {
    with_old_loader(|loader| {
        let mut npdm = NpdmFile::new(SYSTEM_ID);
        npdm.set_address_space(ProcessAddressSpace::BIT_32);
        let main = NsoFile::new(1, [0x100; 3], 0x4000_0000, Compression::None);
        let content = Content::default();
        content
            .files
            .add("/main.npdm", npdm.build())
            .add("/main", main.build());
        loader.system().install(SYSTEM, &content);
        assert_eq!(start(loader, SYSTEM).err(), Some(svc::OUT_OF_MEMORY));
    });
}
