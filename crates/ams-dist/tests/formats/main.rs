// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The expected values are SHA-256 hashes of what the devkitPro tools and the
//! Python scripts of Atmosphere make from the same inputs.

mod inputs;
mod release;

use std::path::Path;

use ams_dist::package3::{self, Parts, Versions};
use ams_dist::{dist, image, nro, zip};
use ams_pack::{Descriptor, kip, npdm};
use ams_pack_mock::{Segment, elf, noise, program};

fn hash(data: &[u8]) -> String {
    ams_crypto::sha256(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn repository() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

/// The descriptions of the programs that `npdmtool` takes.
const NPDMS: [(&str, &str); 15] = [
    (
        "LogManager",
        "f74fbb578aaa62aa100658d128600287e58a9889f39b2a61b3d834104bbc1638",
    ),
    (
        "TioServer",
        "f967b77657fc181acaabc4900d3f89a1cefac2cbd7d9bbd4529f73b3d02a22c8",
    ),
    (
        "boot2",
        "fcdad57078de7264c6d1dc33fcd80d4931207be8f5b579946e9d62fd4c19f5ec",
    ),
    (
        "creport",
        "0b803a85686d1b24c9939f58ff4d44cc738ed7f314389d7b95910e5dd9d99824",
    ),
    (
        "cs",
        "6b14379d534b55b67f580eb3e5c6213c5a9c459e877ba5d6f511d6db63746f7a",
    ),
    (
        "dmnt",
        "c56ae58f7ecda4c056631be8037c96782fc3f288c31a29e98d87175bbac4e585",
    ),
    (
        "dmnt.gen2",
        "aa0f3457ea259a34b1ee7fd0273c401d6cb498690bbd0fcca99749db670e39f5",
    ),
    (
        "eclct.stub",
        "cbfc1c71fd1ea66697f211225c74d6c22e055a34ff6eaac8cff735d0a37f5cb2",
    ),
    (
        "erpt",
        "29c4d7419b5adc880d536e95ff15e8b1c3d201773e953f432c676fb9f1cecce3",
    ),
    (
        "fatal",
        "fa85684378d2cd22b3ba74787ebc1e71576679e0cdb9510774b26d02ddf4e14f",
    ),
    (
        "htc",
        "f041257ee48caa49efc39da7e3719a68e3815bfd1293ab95f2891b400a63a8ba",
    ),
    (
        "jpegdec",
        "ad050ae60925f685b1704a84c0715871e63c1a5e5ed63e62da01d05e7e221e4f",
    ),
    (
        "memlet",
        "e1d3231def09d4b3e91514a2d50bb866b835222ea423dcaaa687ac2511379da0",
    ),
    (
        "pgl",
        "cc68b971f8c406accf64426432d745fc3f1909ac4024103067c492a516516b2c",
    ),
    (
        "ro",
        "f02d265ce6788d5bf038880404347bdc7e1de34f6c01ed88c74ae35adc4b16e8",
    ),
];

/// The descriptions of the initial processes, with the KIP of [`program`].
const KIPS: [(&str, &str); 8] = [
    (
        "emummc",
        "43c19055fe72340e5dbe670d11188a741a6329e2e8e2b9f9604ceb6b0495176d",
    ),
    (
        "ams_mitm",
        "a0b57dbf94428db221b3da42bd972ea57cbd65141c14d0a63cef6faa174f8fbf",
    ),
    (
        "boot",
        "595edf7a1478f90aa41e7c0e8f6f9750523f72332ebc1e80d891977161efeb40",
    ),
    (
        "loader",
        "9ad4f57c04dae472f538ab56d7f4715a4ae92e94560925e9597e5c5e02fa3b61",
    ),
    (
        "ncm",
        "e91a1935a72fea1abcc3e6a64fc40e0ab8f498ded583a89e485faf91e92ad8ef",
    ),
    (
        "pm",
        "fa9bc99c31833ffa29c8557e7f62f7f7b13e2f014d99185dc108d79089e46528",
    ),
    (
        "sm",
        "f7cfb0ba37efc1fd534337d029f845d724dac0aed7b78044068bfa5d38379e33",
    ),
    (
        "spl",
        "d09ff06b7c68ce8bbd715958a44e75e3863d421ee2fac9cc6c876da64c550c1d",
    ),
];

fn repository_description(name: &str) -> Descriptor {
    let path = match name {
        "emummc" => "crates/ams-dist/tests/formats/emummc.json".to_owned(),
        _ => format!("stratosphere/{name}/{name}.json"),
    };
    Descriptor::parse(&ams_pack::read(&repository().join(path)).unwrap()).unwrap()
}

#[test]
fn kip_matches_elf2kip() {
    let program = program();
    for (name, expected) in KIPS {
        let kip = kip::from_elf(&program, &repository_description(name)).unwrap();
        assert_eq!(hash(&kip), expected, "{name}");
    }
}

#[test]
fn npdm_matches_npdmtool() {
    for (name, expected) in NPDMS {
        let npdm = npdm::from_descriptor(&repository_description(name)).unwrap();
        assert_eq!(hash(&npdm), expected, "{name}");
    }
}

fn word(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

#[test]
fn nro_matches_elf2nro_and_nacptool() {
    let control = nro::Control {
        title: "USB File Transfer",
        author: "Atmosphere-NX",
        version: "1.0.0",
    };
    let mut assets = nro::Assets {
        control: Some(control),
        ..nro::Assets::default()
    };
    let nro = nro::from_elf(&inputs::nro_program(), &assets).unwrap();
    assert_eq!(
        hash(&nro),
        "ea63f276e292e48286a15a06a813f1bab3da53b6fa33559528a2b7a118e7e290"
    );

    // With `--icon` and `--romfs`. The tool copies the files without a look at them.
    let (icon, romfs) = (noise(0x123, 27, 256), noise(0x456, 28, 256));
    assets.icon = &icon;
    assets.romfs = &romfs;
    let nro = nro::from_elf(&inputs::nro_program(), &assets).unwrap();
    assert_eq!(
        hash(&nro),
        "a126c0bee04e6523aeebdee48e463fa9cce45798ec4388a76c60ea99d953c50a"
    );
}

#[test]
fn boot_images_match_the_scripts() {
    let fusee = noise(0x2B000 + 3 * 0x14000, 9, 256);
    let payload = image::fusee_payload(&fusee).unwrap();
    assert_eq!(
        hash(&payload),
        "d403746bf19f9314b75edc9de70bc621117a70acc333b542036e8d60b3cd3f32"
    );
    let packed = image::fusee_lz4(&fusee).unwrap();
    assert_eq!(
        lz4_flex::block::decompress(&packed, payload.len()).unwrap(),
        payload
    );

    let kernel = inputs::kernel(0x5123, 0x2000);
    let loader = noise(0x1801, 19, 256);
    let kips: Vec<Vec<u8>> = [(0, 0x1234), (1, 0x99)]
        .map(|(index, size)| {
            let mut kip = noise(size, 20 + index, 256);
            kip[..4].copy_from_slice(b"KIP1");
            kip
        })
        .into();
    assert_eq!(
        hash(&image::mesosphere(&loader, &kernel, &[]).unwrap()),
        "f74f5e7ca1e526dcfd617dd6985632e4835c9bc2f535ee38bc55beb4856e1305"
    );
    assert_eq!(
        hash(&image::mesosphere(&loader, &kernel, &[&kips[0], &kips[1]]).unwrap()),
        "cfa54e5e012b8a49b67f51c2ba954ff3a64d2cdc5d83f2d0a2aa61c76e7a2548"
    );
}

#[test]
fn exosphere_is_split_at_the_addresses_of_its_header() {
    let start = 0x1F_0000_0000u64;
    let magic = |digit: u64| digit * 0x1111_1111_1111_1111;
    let header = [
        magic(0xA),
        magic(0xB),
        start,
        start,
        start + 0x800,
        start + 0x1000,
        magic(0xC),
        magic(0xD),
    ];
    let mut binary: Vec<u8> = header.iter().flat_map(|word| word.to_le_bytes()).collect();
    let body = noise(0x3000, 23, 4);
    binary.extend_from_slice(&body);
    let (boot_code, program) = image::exosphere_parts(&binary).unwrap();
    assert_eq!((boot_code, program), (&body[..0x800], &body[0x1000..]));
    let (boot_code, _) = image::split_exosphere(&binary).unwrap();
    assert_eq!(
        lz4_flex::block::decompress(&boot_code, 0x800).unwrap(),
        &body[..0x800]
    );
    assert_eq!(image::exosphere(b"stub"), b"stubLENY");
}

#[test]
fn package3_matches_build_package3() {
    let parts = inputs::package3_parts();
    let part = |name: &str| {
        parts
            .iter()
            .find(|part| part.0 == name)
            .unwrap()
            .1
            .as_slice()
    };
    let kips = ["loader", "ncm", "pm", "sm", "boot", "spl", "ams_mitm"];
    let mut parts = Parts {
        warmboot: part("warmboot.bin"),
        tsec_keygen: part("tsec_keygen.bin"),
        mariko_fatal: part("mariko_fatal.bin"),
        fusee_program: part("fusee-program.bin"),
        exosphere: part("exosphere.bin"),
        mesosphere: part("mesosphere.bin"),
        emummc: part("emummc_unpacked.kip"),
        kips: kips.map(|name| part(&format!("{name}.kip"))),
        splash: Some(part("splash.bin")),
        fusee: part("fusee.bin"),
        reboot_stub: part("rebootstub.bin"),
    };
    let versions = Versions::new(0xDEAD_BEEF);
    assert_eq!(
        hash(&package3::build(&parts, &versions).unwrap()),
        "1829036c425796183a85caa67949690dcacb32e29c4af749845f675bcaef3e3e"
    );
    parts.exosphere = part("fusee.bin");
    assert!(package3::build(&parts, &versions).is_err());
}

/// A program whose content depends on the seed, so that no two are mistaken
/// for each other.
fn stand_in(data: &[u8]) -> Vec<u8> {
    elf(&[0, 1, 2].map(|index| Segment {
        address: index * 0x10_0000,
        data: if index == 0 { data } else { &[] },
        memory_size: if index == 0 { data.len() as u64 } else { 0 },
    }))
}

/// A release made from stand-ins for the programs.
#[test]
fn dist_lays_out_the_release() {
    let root = std::env::temp_dir().join(format!("ams-dist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut inputs = dist::Inputs {
        source: root.join("source"),
        target: root.join("target"),
        profile: "release".to_owned(),
        tsec_keygen: None,
        splash: None,
        revision: 0x1234_5678,
        revision_name: "main-12345678".to_owned(),
        allow_missing: false,
        debug: true,
    };
    let error = dist::dist(&inputs, &root.join("out"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("release/daybreak"), "{error}");
    assert!(error.contains("--tsec-keygen"), "{error}");
    assert!(error.contains("daybreak/icon.jpg"), "{error}");
    assert!(!root.join("out").exists());

    let kernel = inputs::kernel(0x1000, 0x1000);
    let fusee = noise(0x2B000 + 3 * 0x14000, 9, 256);
    for (seed, (name, target, file)) in (100..).zip(dist::PROGRAMS) {
        let folder = inputs.target.join(target).join("release");
        std::fs::create_dir_all(&folder).unwrap();
        let content = match name {
            "kernel" => stand_in(&kernel),
            "fusee" => stand_in(&fusee),
            "reboot_to_payload" | "daybreak" | "haze" => inputs::nro_program(),
            "emummc" | "loader" | "ncm" | "pm" | "sm" | "boot" | "spl" | "ams_mitm" => program(),
            _ => stand_in(&noise(0x700, seed, 4)),
        };
        std::fs::write(folder.join(file), content).unwrap();

        let folder = Path::new("stratosphere").join(name);
        let description = folder.join(format!("{name}.json"));
        if repository().join(&description).is_file() {
            std::fs::create_dir_all(inputs.source.join(folder)).unwrap();
            let copy = inputs.source.join(&description);
            std::fs::copy(repository().join(&description), copy).unwrap();
        }
    }
    let emummc = root.join("emummc-oxide/program");
    std::fs::create_dir_all(&emummc).unwrap();
    std::fs::write(emummc.join("emummc.json"), include_bytes!("emummc.json")).unwrap();
    for icon in [
        "troposphere/daybreak/icon.jpg",
        "troposphere/haze/icon.jpg",
        "troposphere/reboot_to_payload/reboot_to_payload.jpg",
    ] {
        let path = inputs.source.join(icon);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "icon").unwrap();
    }
    let tsec_keygen = noise(0x100, 1, 256);
    let key = root.join("tsec_keygen.bin");
    std::fs::write(&key, &tsec_keygen).unwrap();
    inputs.tsec_keygen = Some(key);

    // A region that a section fills to its end with zeros behind its content.
    let script = inputs.source.join("exosphere/warmboot");
    std::fs::create_dir_all(&script).unwrap();
    std::fs::write(
        script.join("program.ld"),
        "MEMORY\n{\n    main : ORIGIN = 0x0, LENGTH = 1K - 0x300\n}\n",
    )
    .unwrap();
    let warmboot = inputs.target.join("thumbv4t-none-eabi/release/warmboot");
    let mut content = vec![0; 0x100];
    content[..0x30].fill(1);
    std::fs::write(warmboot, stand_in(&content)).unwrap();

    let out = root.join("out");
    let made = dist::dist(&inputs, &out).unwrap();
    let region = &made.regions[0];
    assert_eq!((region.program, region.name.as_str()), ("warmboot", "main"));
    assert_eq!((region.free, region.size), (0xD0, 0x100));
    assert!(made.folder.ends_with("atmosphere-1.12.3-main-12345678"));
    assert!(made.missing.is_empty());
    let check = |folder: &Path, archive: &Path| {
        release::Release {
            folder,
            source: repository(),
            target: &inputs.target,
            tsec_keygen: &tsec_keygen,
            revision: 0x1234_5678,
        }
        .check(archive);
    };
    check(&made.folder, &made.archive);
    for file in [
        "atmosphere/config_templates/exosphere.ini",
        "atmosphere/hbl_html/accessible-urls/accessible-urls.txt",
        "switch/daybreak.nro",
        "switch/haze.nro",
        "switch/reboot_to_payload.nro",
    ] {
        assert!(made.folder.join(file).is_file(), "{file}");
    }
    let nro = std::fs::read(made.folder.join("switch/daybreak.nro")).unwrap();
    let assets = &nro[word(&nro, 0x18) as usize..];
    assert_eq!(&assets[..4], b"ASET");
    let part = |at| &assets[word(assets, at) as usize..][..word(assets, at + 8) as usize];
    assert_eq!(part(0x08), b"icon");
    assert_eq!(&part(0x18)[..9], b"Daybreak\0");

    let elves = release::unzip(&std::fs::read(made.debug_archive.unwrap()).unwrap());
    assert!(elves.contains_key("exosphere-warmboot.elf"));
    assert!(elves.contains_key("jpegdec.elf"));
    assert!(elves.contains_key("dmnt.gen2.elf"));
    assert!(!elves.contains_key("emummc.elf"));
    let error = dist::dist(&inputs, &out).unwrap_err().to_string();
    assert!(error.contains("already there"), "{error}");

    // `svc #0x7B`, which `ro` may not make.
    let programs = inputs
        .target
        .join("aarch64-nintendo-switch-freestanding/release");
    let program = stand_in(&0xD400_0F61u32.to_le_bytes());
    std::fs::write(programs.join("ro"), program).unwrap();
    let error = dist::dist(&inputs, &root.join("partial"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("\"0x7b\""), "{error}");

    // Without a program, only an incomplete release can be made.
    for name in ["loader", "ro"] {
        std::fs::remove_file(programs.join(name)).unwrap();
    }
    let error = dist::dist(&inputs, &root.join("partial"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("the program loader"), "{error}");
    assert!(!root.join("partial").exists());
    inputs.allow_missing = true;
    inputs.debug = false;
    let partial = dist::dist(&inputs, &root.join("partial")).unwrap();
    assert_eq!(partial.missing, ["loader", "ro"]);
    assert!(
        partial
            .folder
            .ends_with("atmosphere-1.12.3-main-12345678-incomplete")
    );

    assert!(partial.folder.join("INCOMPLETE.txt").is_file());
    release::Release {
        folder: &partial.folder,
        source: repository(),
        target: &inputs.target,
        tsec_keygen: &tsec_keygen,
        revision: 0x1234_5678,
    }
    .check(&partial.archive);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn zip_reads_back() {
    let entries = [
        ("a/".to_owned(), Vec::new()),
        ("a/noise".to_owned(), noise(0x1000, 5, 256)),
        ("text".to_owned(), noise(0x1000, 6, 2)),
    ];
    for level in [1, 6] {
        let files = release::unzip(&zip::build(&entries, level).unwrap());
        assert!(files.into_iter().eq(entries.iter().cloned()));
    }
}

/// Builds every program and checks the release, with made-up keys. It takes long:
/// `cargo test -p ams-dist --release -- --ignored`
#[test]
#[ignore = "builds every program"]
fn full_release() {
    let root = std::env::temp_dir().join(format!("ams-dist-release-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let names = include_str!("../../src/keys.tsv")
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let name = fields.next().filter(|name| !name.starts_with('#'))?;
            let size: usize = fields.next()?.parse().ok()?;
            Some(format!("{name} = {}\n", "11".repeat(size)))
        });
    let keys = root.join("keys");
    std::fs::write(&keys, names.collect::<String>()).unwrap();
    let tsec_keygen = vec![0x11; 0x1F00];
    let key = root.join("tsec_keygen.bin");
    std::fs::write(&key, &tsec_keygen).unwrap();

    let target = std::env::var_os("AMS_DIST_TEST_TARGET")
        .map_or_else(|| repository().join("target"), std::path::PathBuf::from);
    let options = ams_dist::release::Options {
        repository: repository().to_owned(),
        target: target.clone(),
        keys: Some(keys),
        tsec_keygen: Some(key),
        splash: None,
        revision: Some("12345678".to_owned()),
        allow_missing: true,
        debug: true,
        assertions: false,
    };
    let made = ams_dist::release::build(&options, &root.join("out")).unwrap();
    for (name, size, limit) in &made.sizes {
        println!("{name}: {size:#x} of {limit:#x}");
    }
    println!("missing: {}", made.missing.join(", "));
    release::Release {
        folder: &made.folder,
        source: repository(),
        target: &target,
        tsec_keygen: &tsec_keygen,
        revision: 0x1234_5678,
    }
    .check(&made.archive);
    std::fs::remove_dir_all(&root).unwrap();
}
