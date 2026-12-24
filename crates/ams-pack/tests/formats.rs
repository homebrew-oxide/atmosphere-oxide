// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The expected values are SHA-256 hashes of what the devkitPro tools and the
//! Python scripts of Atmosphere make from the same inputs.

use ams_pack::{Descriptor, blz, elf::Elf, kip, npdm, nso, nsp, pfs0, romfs};
use ams_pack_mock::{DESCRIPTION, Image, Segment, elf, noise, program};

fn hash(data: &[u8]) -> String {
    ams_crypto::sha256(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn description() -> Descriptor {
    Descriptor::parse(DESCRIPTION.as_bytes()).unwrap()
}

fn word(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

/// Files with names whose order differs between paths and folders.
const TREE: [(&str, &[u8]); 9] = [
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
fn many_files() -> Vec<(String, Vec<u8>)> {
    let nested = (0..400).map(|i| {
        let path = format!("d{}/s{}/file-{i:04}.bin", i % 23, i % 7);
        (path, noise(i % 50, i as u32, 256))
    });
    let top = (0..40).map(|i| (format!("top{i}"), Vec::new()));
    nested.chain(top).collect()
}

#[test]
fn kip_matches_elf2kip() {
    let kip = kip::from_elf(&program(), &description()).unwrap();
    assert_eq!(
        hash(&kip),
        "469b11ec3bfff4b5176b02d65ec2b36271cac8afa4d92199389f7005a07339d5"
    );
}

#[test]
fn npdm_matches_npdmtool() {
    let npdm = npdm::from_descriptor(&description()).unwrap();
    assert_eq!(
        hash(&npdm),
        "cec8b067b24201f9a68edc67c3588789f2e7e1ba63ad9b8dfa639545520d3b34"
    );
}

/// `elf2kip` gives such a program no zeroed memory.
#[test]
fn zeroed_memory_in_its_own_segment_ends_on_a_page() {
    let zeroed = |address, memory_size| Segment {
        address,
        data: &[],
        memory_size,
    };
    let content = |address, data| Segment {
        address,
        data,
        memory_size: 0x800,
    };
    let data = noise(0x800, 1, 256);
    let program = elf(&[
        content(0, &data),
        content(0x1000, &data),
        content(0x2000, &data),
        zeroed(0x3000, 0x2348),
    ]);
    let kip = kip::from_elf(&program, &description()).unwrap();
    assert_eq!((word(&kip, 0x50), word(&kip, 0x54)), (0x3000, 0x3000));
    let nso = nso::from_elf(&program, None).unwrap();
    assert_eq!(word(&nso, 0x3C), 0x5348 - 0x2800);
}

#[test]
fn unpacked_and_flat_kips() {
    let program = program();
    let packed = kip::from_elf(&program, &description()).unwrap();
    let plain = kip::unpack(&packed).unwrap();
    assert_eq!(plain[0x1F] & 7, 0);
    for segment in 0..3 {
        let header = 0x20 + 0x10 * segment;
        assert_eq!(word(&plain, header + 4), word(&plain, header + 8));
    }
    let loaded = Elf::parse(&program).unwrap().program().unwrap();
    let (image, capabilities) = kip::flatten(&packed).unwrap();
    assert_eq!(kip::flatten(&plain).unwrap().0, image);
    assert_eq!(capabilities, packed[0x80..0x100]);
    let mut expected = vec![0; image.len()];
    for (address, data) in loaded.segments {
        expected[address as usize..address as usize + data.len()].copy_from_slice(data);
    }
    assert_eq!(image, expected);
}

#[test]
fn blz_unpacks_what_it_packs() {
    for size in [0, 1, 3, 8, 100, 0x1003, 0x3000] {
        for range in [1, 3, 256] {
            let data = noise(size, 5, range);
            let packed = blz::compress(&data);
            assert_eq!(packed.len() % 4, 0);
            assert_eq!(
                blz::decompress(&packed, size).unwrap(),
                data,
                "{size} {range}"
            );
        }
    }
    assert!(blz::decompress(&[1, 0, 0, 0], 8).is_err());
}

#[test]
fn nso_matches_elf2nso_apart_from_the_lz4_choices() {
    let program = program();
    let nso = nso::from_elf(&program, None).unwrap();
    let mut header = nso[..0x100].to_vec();
    let loaded = Elf::parse(&program).unwrap().program().unwrap();
    for (index, (_, data)) in loaded.segments.into_iter().enumerate() {
        let offset = word(&nso, 0x10 + 0x10 * index) as usize;
        let size = word(&nso, 0x60 + 4 * index) as usize;
        let unpacked = lz4_flex::block::decompress(&nso[offset..offset + size], data.len());
        assert_eq!(unpacked.unwrap(), data);
    }
    // The places that depend on the sizes of the compressed segments.
    for offset in [0x20, 0x30, 0x60, 0x64, 0x68] {
        header[offset..offset + 4].fill(0);
    }
    assert_eq!(
        hash(&header),
        "132e0eca940b440a2f80e7d94c0957b2de3135f156fb5c84c896c4dab0019bd8"
    );

    let named = nso::from_elf(&program, Some("boot2")).unwrap();
    assert_eq!((word(&named, 0x1C), word(&named, 0x2C)), (0x100, 6));
    assert_eq!(&named[0x100..0x106], b"boot2\0");
    assert_eq!(word(&named, 0x10), 0x106);
}

#[test]
fn raw_binary_matches_objcopy() {
    let program = program();
    let elf = Elf::parse(&program).unwrap();
    assert_eq!(
        hash(&elf.raw_binary(false).unwrap()),
        "fc8af26e1bb5d537a5305034372c9c8568b4a392969478171c6bdcf6425d1e06"
    );
    assert_eq!(
        hash(&elf.raw_binary(true).unwrap()),
        "48600b4cfbbcd46eed7dc1993dad778b8412a7f4ade3780058127aaf53c041e2"
    );
}

#[test]
fn romfs_matches_build_romfs() {
    let mut tree = romfs::Tree::default();
    for (path, data) in TREE {
        tree.add_file(path, data.to_vec());
    }
    tree.add_directory("emptydir/inner");
    let mut many = romfs::Tree::default();
    for (path, data) in many_files() {
        many.add_file(&path, data);
    }
    // The reference tree for this value has no empty folder.
    let mut plain = romfs::Tree::default();
    for (path, data) in TREE {
        plain.add_file(path, data.to_vec());
    }
    assert_eq!(
        hash(&plain.build().unwrap()),
        "810a7af699793aee78f5f6469e5bb81daa254c57b40172583ba33c9d1b560621"
    );
    assert_eq!(
        hash(&many.build().unwrap()),
        "fc96c5440f46e63a1d9cc8325a90cf6e5990c2b596564f7f7fcd6fe5d32aa009"
    );
    read_back(&tree.build().unwrap());
}

/// The reader of the console finds every file.
fn read_back(image: &[u8]) {
    let romfs = nx_format::romfs::RomFs::new(Image(image), 0).unwrap();
    for (path, data) in TREE {
        let mut file = romfs.open(&format!("/{path}")).unwrap();
        let mut content = vec![0; data.len()];
        assert_eq!(file.read(&mut content), Ok(data.len()));
        assert_eq!(content, data);
    }
    assert!(romfs.metadata("/emptydir/inner").unwrap().is_directory());
}

#[test]
fn pfs0_matches_build_pfs0() {
    assert_eq!(
        hash(&pfs0::build(&[("main", b"code")]).unwrap()),
        "981c4874b905a6638dd396e26baae122543de3d0323d0bd03e6a1f5e7a770c33"
    );
}

/// A description of a program that may use some calls and services.
fn permissions(calls: &str, services: &str) -> Descriptor {
    let json = format!(
        r#"{{
            "name": "example",
            "program_id": "0x0100000000000009",
            "program_id_range_min": "0x0100000000000009",
            "program_id_range_max": "0x0100000000000009",
            "main_thread_stack_size": "0x4000",
            "main_thread_priority": 49,
            "default_cpu_id": 3,
            "address_space_type": 1,
            "is_64_bit": true,
            "is_retail": true,
            "pool_partition": 2,
            "filesystem_access": {{ "permissions": "0x0" }},
            "service_access": [{services}],
            "kernel_capabilities": [{{ "type": "syscalls", "value": {{ {calls} }} }}]
        }}"#
    );
    Descriptor::parse(json.as_bytes()).unwrap()
}

#[test]
fn nsp_has_the_program_and_its_permissions() {
    let program = program();
    let descriptor = permissions("", r#""fatal:u""#);
    let main = nso::from_elf(&program, None).unwrap();
    let meta = npdm::from_descriptor(&descriptor).unwrap();
    let expected = pfs0::build(&[("main", &main), ("main.npdm", &meta)]).unwrap();
    assert_eq!(nsp::from_elf(&program, &descriptor).unwrap(), expected);
}

#[test]
fn names_what_the_description_does_not_allow() {
    // `svc #0x1F`, `svc #0x21`, `svc #0x7F`, and `brk #0x21`.
    let code: Vec<u8> = [0xD400_03E1u32, 0xD400_0421, 0xD400_0FE1, 0xD420_0420]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let program = elf(&[&code[..], &[], &[]].map(|data| Segment {
        address: if data.is_empty() { 0x1000 } else { 0 },
        data,
        memory_size: data.len() as u64,
    }));
    let services = r#""fatal:u""#;
    let one = permissions(r#""svcSendSyncRequest": "0x21""#, services);
    let missing =
        "\n    \"svcConnectToNamedPort\": \"0x1f\",\n    \"svcCallSecureMonitor\": \"0x7f\"";
    for warnings in [nsp::warnings(&program, &one), kip::warnings(&program, &one)] {
        let warnings = warnings.unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].ends_with(missing), "{warnings:?}");
    }
    // The program may never make them.
    assert!(nsp::from_elf(&program, &one).is_ok() && kip::from_elf(&program, &one).is_ok());

    let calls = r#""a": "0x1F", "b": "0x21", "c": 127"#;
    let descriptor = permissions(calls, services);
    assert!(nsp::warnings(&program, &descriptor).unwrap().is_empty());
    // Only initial processes can do without services.
    let descriptor = permissions(calls, "");
    assert!(kip::from_elf(&program, &descriptor).is_ok());
    let error = nsp::from_elf(&program, &descriptor).unwrap_err();
    assert!(error.to_string().contains("service_access"), "{error}");
}

#[test]
fn names_a_stack_that_is_not_there() {
    let program = program();
    let warnings = |size: &str| {
        let json = DESCRIPTION.replace(r#""0x4000""#, size);
        let descriptor = Descriptor::parse(json.as_bytes()).unwrap();
        let of_kip = kip::warnings(&program, &descriptor).unwrap().len();
        (nsp::warnings(&program, &descriptor).unwrap().len(), of_kip)
    };
    assert_eq!(warnings(r#""0x4000""#), (0, 0));
    assert_eq!(warnings(r#""0x4800""#), (0, 1));
    assert_eq!(warnings("0"), (1, 1));
}
