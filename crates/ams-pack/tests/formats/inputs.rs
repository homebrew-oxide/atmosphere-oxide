// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Programs and files that the tests make up.

/// Bytes that look random and are the same on every run. A small `range` makes
/// them compressible.
pub fn noise(size: usize, seed: u32, range: u32) -> Vec<u8> {
    let mut state = seed;
    (0..size)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 16) % range) as u8
        })
        .collect()
}

pub struct Segment<'a> {
    pub address: u64,
    pub data: &'a [u8],
    pub memory_size: u64,
}

const NAMES: &[u8] = b"\0.text\0.rodata\0.data\0.bss\0.note\0.shstrtab\0";

/// A 64-bit ELF file with a segment and a section for every part, a section for
/// zeroed memory behind the last one, and a build identifier.
pub fn elf(segments: &[Segment<'_>]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut program_headers = Vec::new();
    let mut sections = vec![[0u64; 6]];
    let put = |out: &mut Vec<u8>, data: &[u8]| {
        out.resize(out.len().next_multiple_of(0x1000), 0);
        let offset = 0x1000 + out.len() as u64;
        out.extend_from_slice(data);
        offset
    };
    for (index, segment) in segments.iter().enumerate() {
        let offset = put(&mut body, segment.data);
        let size = segment.data.len() as u64;
        program_headers.push([offset, segment.address, size, segment.memory_size]);
        if size != 0 {
            let name = [1, 7, 15][index.min(2)];
            sections.push([name, 1, 2, segment.address, offset, size]);
        }
        if segment.memory_size > size {
            let start = segment.address + size;
            sections.push([21, 8, 2, start, offset + size, segment.memory_size - size]);
        }
    }
    let mut note = Vec::new();
    for word in [4u32, 20, 3] {
        note.extend(word.to_le_bytes());
    }
    note.extend(b"GNU\0");
    note.extend(1..=20);
    let offset = put(&mut body, &note);
    sections.push([26, 7, 0, 0, offset, note.len() as u64]);
    let offset = put(&mut body, NAMES);
    sections.push([32, 3, 0, 0, offset, NAMES.len() as u64]);
    body.resize(body.len().next_multiple_of(8), 0);
    let section_table = 0x1000 + body.len() as u64;
    let section_count = sections.len() as u16;
    for [name, kind, flags, address, offset, size] in sections {
        body.extend((name as u32).to_le_bytes());
        body.extend((kind as u32).to_le_bytes());
        for value in [flags, address, offset, size] {
            body.extend(value.to_le_bytes());
        }
        body.extend([0; 8]);
        body.extend(1u64.to_le_bytes());
        body.extend([0; 8]);
    }

    let mut out = b"\x7fELF\x02\x01\x01".to_vec();
    out.resize(16, 0);
    for half in [2u16, 183] {
        out.extend(half.to_le_bytes());
    }
    out.extend(1u32.to_le_bytes());
    for word in [0, 64, section_table] {
        out.extend(word.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes());
    let count = program_headers.len() as u16;
    for half in [64, 56, count, 64, section_count, section_count - 1] {
        out.extend(half.to_le_bytes());
    }
    for [offset, address, size, memory_size] in program_headers {
        out.extend(1u32.to_le_bytes());
        out.extend(6u32.to_le_bytes());
        for value in [offset, address, address, size, memory_size, 0x1000] {
            out.extend(value.to_le_bytes());
        }
    }
    out.resize(0x1000, 0);
    out.extend(body);
    out
}

/// Code, constants and variables with zeroed memory behind them. The first
/// segment is compressible, the second is not.
pub fn program() -> Vec<u8> {
    let text = noise(0x2345, 1, 3);
    let constants = noise(0x801, 2, 256);
    let mut variables = noise(0x400, 3, 256);
    variables.resize(0x2400, 0);
    elf(&[
        Segment {
            address: 0,
            data: &text,
            memory_size: text.len() as u64,
        },
        Segment {
            address: 0x3000,
            data: &constants,
            memory_size: constants.len() as u64,
        },
        Segment {
            address: 0x4000,
            data: &variables,
            memory_size: 0x5001,
        },
    ])
}

/// A description with every field and capability.
pub const DESCRIPTION: &str = r#"{
    "name": "abcdefghijklmnopqrstuv",
    "title_id": "0x0100000000000001",
    "program_id": "0x0100000000000009",
    "title_id_range_min": "0x0100000000000002",
    "title_id_range_max": "0x0100000000000003",
    "main_thread_stack_size": "0x4000",
    "main_thread_priority": 49,
    "default_cpu_id": 3,
    "process_category": 1,
    "address_space_type": 1,
    "is_64_bit": true,
    "is_retail": false,
    "pool_partition": 3,
    "optimize_memory_allocation": true,
    "disable_device_address_space_merge": true,
    "enable_alias_region_extra_size": true,
    "prevent_code_reads": true,
    "signature_key_generation": 3,
    "system_resource_size": "0x200000",
    "use_secure_memory": false,
    "immortal": false,
    "filesystem_access": {
        "permissions": "0x4000000000000000",
        "content_owner_ids": ["0x0100000000000001", "0x0100000000000002"],
        "save_data_owner_ids": [
            {"accessibility": 1, "id": "0x0100000000000005"},
            {"accessibility": 3, "id": "0x0100000000000004"},
            {"accessibility": 2, "id": "0x0100000000000007"}
        ]
    },
    "service_access": ["a", "x:*", "fsp-srv"],
    "service_host": ["bb", "12345678"],
    "kernel_capabilities": [
        {"type": "kernel_flags", "value": {"highest_thread_priority": 59, "lowest_thread_priority": 28, "lowest_cpu_id": 0, "highest_cpu_id": 3}},
        {"type": "syscalls", "value": {"a": 1, "b": "0x17", "c": 24, "d": "0x7f", "e": "0xbf"}},
        {"type": "map", "value": {"address": "0x1234567000", "size": "0x3000", "is_ro": true, "is_io": false}},
        {"type": "map_page", "value": "0x60006000"},
        {"type": "map_region", "value": [{"region_type": 1, "is_ro": true}, {"region_type": 2, "is_ro": false}, {"region_type": 3, "is_ro": true}]},
        {"type": "irq_pair", "value": [null, 5]},
        {"type": "application_type", "value": 2},
        {"type": "min_kernel_version", "value": "0x91"},
        {"type": "handle_table_size", "value": 1023},
        {"type": "debug_flags", "value": {"allow_debug": false, "force_debug": true, "force_debug_prod": false}}
    ]
}"#;

/// Files with names whose order differs between paths and folders.
pub const TREE: [(&str, &[u8]); 9] = [
    ("zz", b"1"),
    ("a/x", b"22"),
    ("a-b/y", b"333"),
    ("b/e", b""),
    ("a/z/deep", b"5555"),
    ("_x", b"u"),
    ("a.txt", b"7"),
    ("Q", b""),
    ("\u{fc}/\u{df}", b"u8"),
];

/// Enough files for hash tables with a prime number of buckets.
pub fn many_files() -> Vec<(String, Vec<u8>)> {
    let nested = (0..400).map(|i| {
        let path = format!("d{}/s{}/file-{i:04}.bin", i % 23, i % 7);
        (path, noise(i % 50, i as u32, 256))
    });
    let top = (0..40).map(|i| (format!("top{i}"), Vec::new()));
    nested.chain(top).collect()
}

/// The parts of a `package3`, with the names that the command line takes.
pub fn package3_parts() -> Vec<(&'static str, Vec<u8>)> {
    let kip = |seed, size| {
        let mut data = noise(size, seed, 256);
        data[..4].copy_from_slice(b"KIP1");
        data
    };
    vec![
        ("emummc_unpacked.kip", kip(1, 0x8008)),
        ("loader.kip", kip(2, 0x1001)),
        ("ncm.kip", kip(3, 0x2000)),
        ("pm.kip", kip(4, 0x333)),
        ("sm.kip", kip(5, 0x4447)),
        ("boot.kip", kip(6, 0x555)),
        ("spl.kip", kip(7, 0x6660)),
        ("ams_mitm.kip", kip(8, 0x7777)),
        ("fusee-program.bin", noise(0x2B000 + 3 * 0x14000, 9, 256)),
        ("fusee.bin", noise(0x1FFF0, 10, 256)),
        ("exosphere.bin", noise(0xC001, 11, 256)),
        ("warmboot.bin", noise(0x1234, 12, 256)),
        ("mariko_fatal.bin", noise(0x1C000, 13, 256)),
        ("rebootstub.bin", noise(0x801, 14, 256)),
        ("mesosphere.bin", noise(0xA0000, 15, 256)),
        ("tsec_keygen.bin", noise(0x1F00, 16, 256)),
        ("splash.bin", noise(0x3C0000, 17, 256)),
    ]
}

/// A kernel binary whose memory ends `extra` bytes behind the file.
pub fn kernel(size: usize, extra: usize) -> Vec<u8> {
    const METADATA: usize = 0x200;
    let mut out = noise(size, 18, 256);
    out[4..8].copy_from_slice(b"MSS1");
    out[8..12].copy_from_slice(&(METADATA as u32).to_le_bytes());
    let end = size + extra - (METADATA + 0x14);
    for (index, value) in [end - 0x400, end, end].into_iter().enumerate() {
        let at = METADATA + 0x2C + index * 4;
        out[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
    }
    out
}

/// A program whose segments follow each other, as `elf2nro` expects them.
pub fn nro_program() -> Vec<u8> {
    let text = noise(0x345, 24, 256);
    let constants = noise(0x100, 25, 256);
    let variables = noise(0x1100, 26, 256);
    elf(&[
        Segment {
            address: 0,
            data: &text,
            memory_size: text.len() as u64,
        },
        Segment {
            address: 0x1000,
            data: &constants,
            memory_size: constants.len() as u64,
        },
        Segment {
            address: 0x2000,
            data: &variables,
            memory_size: 0x2F00,
        },
    ])
}
