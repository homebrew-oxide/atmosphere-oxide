// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Reads a release back with readers that share nothing with the writers, and
//! compares it with the ELF files that it was made from. The layout of
//! `package3` is that of `fusee/build_package3.py`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ams_crypto::sha256;
use ams_pack_mock::Image;

const BOOT: &str = "thumbv4t-none-eabi";
const BARE: &str = "aarch64-unknown-none-softfloat";
const HORIZON: &str = "aarch64-nintendo-switch-freestanding";
const PACKAGE3_SIZE: usize = 0x80_0000;

/// The initial processes as (folder, name in `package3`, limit of the folder).
const KIPS: [(&str, &str); 7] = [
    ("loader", "Loader"),
    ("ncm", "NCM"),
    ("pm", "ProcessManager"),
    ("sm", "sm"),
    ("boot", "boot"),
    ("spl", "spl"),
    ("ams_mitm", "ams_mitm"),
];

/// The system modules of the release.
const MODULES: [&str; 14] = [
    "LogManager",
    "TioServer",
    "boot2",
    "creport",
    "cs",
    "dmnt",
    "dmnt.gen2",
    "eclct.stub",
    "erpt",
    "fatal",
    "htc",
    "memlet",
    "pgl",
    "ro",
];

fn binary(name: &str) -> &str {
    match name {
        "dmnt.gen2" => "dmnt-gen2",
        "eclct.stub" => "eclct-stub",
        name => name,
    }
}

fn u32_at(data: &[u8], at: usize) -> usize {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize
}

fn u64_at(data: &[u8], at: usize) -> usize {
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap()) as usize
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The parts of an ELF file that the checks need.
struct Elf {
    /// (virtual address, physical address, content, size in memory)
    loads: Vec<(usize, usize, Vec<u8>, usize)>,
    /// (address, content, size) of every section that takes memory.
    sections: Vec<(usize, Option<Vec<u8>>, usize, bool)>,
}

impl Elf {
    fn read(path: &Path) -> Self {
        let data = read(path);
        assert_eq!(&data[..4], b"\x7fELF");
        let wide = data[4] == 2;
        let word = |at: usize| {
            if wide {
                u64_at(&data, at)
            } else {
                u32_at(&data, at)
            }
        };
        let half =
            |at: usize| usize::from(u16::from_le_bytes(data[at..at + 2].try_into().unwrap()));
        let (phoff, shoff, phnum, shnum) = if wide {
            (word(0x20), word(0x28), half(0x38), half(0x3C))
        } else {
            (word(0x1C), word(0x20), half(0x2C), half(0x30))
        };
        let shstrndx = half(if wide { 0x3E } else { 0x32 });
        let loads = (0..phnum)
            .map(|index| phoff + index * if wide { 56 } else { 32 })
            .filter(|&at| u32_at(&data, at) == 1)
            .map(|at| {
                let [offset, virtual_address, physical, size, memory] = if wide {
                    [8, 16, 24, 32, 40].map(|field| word(at + field))
                } else {
                    [4, 8, 12, 16, 20].map(|field| word(at + field))
                };
                let content = data[offset..offset + size].to_vec();
                (virtual_address, physical, content, memory)
            })
            .collect();
        let header = |index: usize| shoff + index * if wide { 64 } else { 40 };
        let names = word(header(shstrndx) + if wide { 24 } else { 16 });
        let sections = (0..shnum)
            .map(header)
            .filter(|&at| word(at + 8) & 2 != 0)
            .map(|at| {
                let [address, offset, size] = if wide {
                    [16, 24, 32].map(|field| word(at + field))
                } else {
                    [12, 16, 20].map(|field| word(at + field))
                };
                let zeroed = u32_at(&data, at + 4) == 8;
                let content = (!zeroed).then(|| data[offset..offset + size].to_vec());
                let bss = data[names + u32_at(&data, at)..].starts_with(b".bss\0");
                (address, content, size, bss)
            })
            .collect();
        Self { loads, sections }
    }

    /// Like `objcopy -O binary`, with `.bss` in the file if `zeroed`.
    fn image(&self, zeroed: bool) -> Vec<u8> {
        let pieces: Vec<_> = self
            .sections
            .iter()
            .filter(|(_, content, size, bss)| *size != 0 && (content.is_some() || zeroed && *bss))
            .map(|(address, content, size, _)| {
                let load = self
                    .loads
                    .iter()
                    .find(|load| *address >= load.0 && *address < load.0 + load.3);
                let at = load.map_or(*address, |load| load.1 + (address - load.0));
                (at, content, *size)
            })
            .collect();
        let start = pieces.iter().map(|piece| piece.0).min().unwrap_or(0);
        let mut out = Vec::new();
        for (at, content, size) in pieces {
            let at = at - start;
            out.resize(out.len().max(at + size), 0);
            if let Some(content) = content {
                out[at..at + size].copy_from_slice(content);
            }
        }
        out
    }
}

/// An LZ4 block.
fn lz4(mut packed: &[u8], size: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(size);
    let length = |packed: &mut &[u8], first: usize| {
        let mut length = first;
        if first == 15 {
            loop {
                let byte = packed[0];
                *packed = &packed[1..];
                length += usize::from(byte);
                if byte != 255 {
                    break;
                }
            }
        }
        length
    };
    while let Some((&token, rest)) = packed.split_first() {
        packed = rest;
        let literals = length(&mut packed, usize::from(token >> 4));
        out.extend_from_slice(&packed[..literals]);
        packed = &packed[literals..];
        if packed.is_empty() {
            break;
        }
        let distance = usize::from(u16::from_le_bytes([packed[0], packed[1]]));
        packed = &packed[2..];
        for _ in 0..length(&mut packed, usize::from(token & 15)) + 4 {
            out.push(out[out.len() - distance]);
        }
    }
    assert_eq!(out.len(), size);
    out
}

/// The backwards LZ77 of KIP segments.
fn blz(packed: &[u8], size: usize) -> Vec<u8> {
    let mut out = vec![0; size];
    if size == 0 {
        return out;
    }
    let end = packed.len();
    // Data that does not get smaller is stored as it is.
    if u32_at(packed, end - 4) == 0 {
        out.copy_from_slice(&packed[..size]);
        return out;
    }
    let total = u32_at(packed, end - 12);
    let start = end - total;
    let mut input = total - u32_at(packed, end - 8);
    let mut output = total + u32_at(packed, end - 4);
    assert_eq!(start + output, size);
    out[..start].copy_from_slice(&packed[..start]);
    let body = &packed[start..];
    while output != 0 {
        input -= 1;
        let control = body[input];
        for bit in 0..8 {
            if output == 0 {
                break;
            }
            if control & (0x80 >> bit) == 0 {
                input -= 1;
                output -= 1;
                out[start + output] = body[input];
            } else {
                input -= 2;
                let pair = usize::from(u16::from_le_bytes([body[input], body[input + 1]]));
                let count = ((pair >> 12) + 3).min(output);
                let distance = (pair & 0xFFF) + 3;
                for _ in 0..count {
                    output -= 1;
                    out[start + output] = out[start + output + distance];
                }
            }
        }
    }
    out
}

/// A program identifier of a description.
fn program_id(source: &Path, path: &str) -> usize {
    let text = read(&source.join(path));
    let json: serde_json::Value = serde_json::from_slice(&text).unwrap();
    let id = json.get("program_id").unwrap_or(&json["title_id"]);
    let id = id.as_str().unwrap().trim_start_matches("0x");
    usize::from_str_radix(id, 16).unwrap()
}

pub struct Release<'a> {
    pub folder: &'a Path,
    /// The repository.
    pub source: &'a Path,
    /// The target folder of cargo.
    pub target: &'a Path,
    pub tsec_keygen: &'a [u8],
    pub revision: u32,
}

impl Release<'_> {
    fn program(&self, target: &str, name: &str) -> PathBuf {
        self.target.join(target).join("release").join(binary(name))
    }

    fn built(&self, target: &str, name: &str) -> bool {
        self.program(target, name).is_file()
    }

    fn elf(&self, target: &str, name: &str) -> Elf {
        Elf::read(&self.program(target, name))
    }

    /// The segments of a KIP are those of the ELF file.
    fn check_kip(&self, kip: &[u8], name: &str, description: &str) {
        assert_eq!(&kip[..4], b"KIP1", "{name}");
        assert_eq!(
            u64_at(kip, 0x10),
            program_id(self.source, description),
            "{name}"
        );
        let elf = self.elf(HORIZON, name);
        let mut at = 0x100;
        for (index, load) in elf.loads.iter().enumerate().take(3) {
            let header = 0x20 + index * 0x10;
            let [address, size, packed] = [0, 4, 8].map(|field| u32_at(kip, header + field));
            let data = &kip[at..at + packed];
            at += packed;
            let data = if kip[0x1F] & (1 << index) != 0 {
                blz(data, size)
            } else {
                data.to_vec()
            };
            assert_eq!(address, load.0, "{name} segment {index}");
            assert!(data == load.2, "{name} segment {index}");
        }
        assert_eq!(at, kip.len(), "{name}");
        let memory_end = elf.loads.iter().map(|load| load.0 + load.3).max().unwrap();
        assert_eq!(
            u32_at(kip, 0x50) + u32_at(kip, 0x54),
            memory_end.next_multiple_of(0x1000),
            "{name}"
        );
    }

    fn check_package3(&self) {
        let file = read(&self.folder.join("atmosphere/package3"));
        assert_eq!(file.len(), PACKAGE3_SIZE);
        assert_eq!(&file[..4], b"PK31");
        assert_eq!(&file[0x20..0x24], b"FSS0");
        assert_eq!(u32_at(&file, 4), 0x20);
        assert_eq!(u32_at(&file, 8), 0);
        assert_eq!(u32_at(&file, 0x24), PACKAGE3_SIZE);
        assert_eq!(u32_at(&file, 0x2C), 0x40);
        let supported = ams_common::SUPPORTED_HOS_VERSION;
        let release = ams_common::RELEASE_VERSION;
        assert_eq!(
            file[0x34..0x38],
            [0, supported.micro, supported.minor, supported.major]
        );
        assert_eq!(
            file[0x38..0x3C],
            [0, release.micro, release.minor, release.major]
        );
        assert_eq!(u32_at(&file, 0x3C), self.revision as usize);

        let kips: Vec<_> = KIPS
            .iter()
            .filter(|kip| self.built(HORIZON, kip.0))
            .collect();
        assert_eq!(u32_at(&file, 0x10), kips.len());
        assert_eq!(u32_at(&file, 0x30), 8 + kips.len());
        let contents: Vec<(&str, usize, &[u8])> = (0..u32_at(&file, 0x30))
            .map(|index| {
                let at = 0x40 + index * 0x20;
                let [offset, size] = [0, 4].map(|field| u32_at(&file, at + field));
                let name = file[at + 0x10..at + 0x20].split(|&byte| byte == 0);
                let name = std::str::from_utf8(name.into_iter().next().unwrap()).unwrap();
                assert_eq!(file[at + 9..at + 12], [0, 0, 0], "{name}");
                (
                    name,
                    usize::from(file[at + 8]),
                    &file[offset..offset + size],
                )
            })
            .collect();
        let expected = [
            ("warmboot", 2, 0x800),
            ("tsec_keygen", 12, 0x2000),
            ("exosphere_fatal", 11, 0x4000),
            ("exosphere", 1, 0x48000),
            ("mesosphere", 10, 0x56000),
            ("fusee", 0, 0x7C_0000),
            ("rebootstub", 3, 0x7E_0000),
            ("emummc", 8, 0x10_0000),
        ];
        for (index, (name, kind, offset)) in expected.into_iter().enumerate() {
            assert_eq!((contents[index].0, contents[index].1), (name, kind));
            assert_eq!(u32_at(&file, 0x40 + index * 0x20), offset, "{name}");
        }
        assert_eq!(u32_at(&file, 0x0C), contents[4].2.len());

        let raw = |target, name| self.elf(target, name).image(true);
        assert!(contents[0].2 == raw(BOOT, "warmboot"));
        assert!(contents[1].2 == self.tsec_keygen);
        assert!(contents[2].2 == raw(BARE, "mariko_fatal"));
        let monitor = [&raw(BARE, "exosphere_loader_stub")[..], b"LENY"].concat();
        assert!(contents[3].2 == monitor);
        self.check_mesosphere(contents[4].2);
        assert!(contents[5].2 == raw(BOOT, "fusee_loader_stub"));
        assert!(contents[6].2 == raw(BOOT, "rebootstub"));

        // The overlays for memory training end with a hash of what is before.
        let fusee = raw(BOOT, "fusee");
        for index in 0..2 {
            let from = 0x2B000 + (index + 1) * 0x14000;
            let at = 0x20000 + index * 0x14000;
            let overlay = &file[at..at + 0x14000];
            assert!(overlay[..0x13FFC] == fusee[from..from + 0x13FFC]);
            assert_eq!(overlay[0x13FFC..], sha256(&overlay[..0x13FFC])[..4]);
        }

        // The emuMMC program is a KIP with plain segments and comes first.
        let mut order = Vec::new();
        if self.built(HORIZON, "emummc") {
            let emummc = contents[7].2;
            assert_eq!(emummc[0x1F] & 7, 0);
            self.check_kip(
                emummc,
                "emummc",
                "crates/ams-dist/tests/formats/emummc.json",
            );
            order.push(emummc);
        }
        for (position, (folder, name)) in kips.iter().enumerate() {
            let content = contents[8 + position];
            assert_eq!((content.0, content.1), (*name, 6));
            let description = format!("stratosphere/{folder}/{folder}.json");
            self.check_kip(content.2, folder, &description);
            order.push(content.2);
        }
        let mut offset = 0;
        let first = usize::from(!self.built(HORIZON, "emummc"));
        for (index, kip) in order.into_iter().enumerate() {
            let meta = 0x400 + (index + first) * 0x30;
            assert_eq!(u64_at(&file, meta), u64_at(kip, 0x10));
            assert_eq!(u32_at(&file, meta + 8), offset);
            assert_eq!(u32_at(&file, meta + 12), kip.len());
            assert_eq!(file[meta + 16..meta + 0x30], sha256(kip));
            assert!(file[0x10_0000 + offset..].starts_with(kip));
            offset = (offset + kip.len()).next_multiple_of(0x10);
        }
        assert!(file[0x40_0000..0x7C_0000].iter().all(|&byte| byte == 0));
    }

    fn check_mesosphere(&self, image: &[u8]) {
        if !self.built(BARE, "kernel") || !self.built(BARE, "kernel_ldr") {
            assert!(image.is_empty());
            return;
        }
        let kernel = self.elf(BARE, "kernel").image(false);
        let loader = self.elf(BARE, "kernel_ldr").image(false);
        // Only the metadata of the kernel changes.
        let metadata = u32_at(&kernel, 8);
        assert!(image[..metadata] == kernel[..metadata]);
        assert!(image[metadata + 0x14..kernel.len()] == kernel[metadata + 0x14..]);
        let loader_at = metadata + 8 + u64_at(image, metadata + 8);
        assert_eq!(loader_at % 0x1000, 0);
        assert!(image[loader_at..].starts_with(&loader));
    }

    fn check_stratosphere(&self) {
        let image = read(&self.folder.join("atmosphere/stratosphere.romfs"));
        let romfs = nx_format::romfs::RomFs::new(Image(&image), 0).unwrap();
        let mut expected = BTreeMap::new();
        for name in MODULES.into_iter().filter(|name| self.built(HORIZON, name)) {
            let description = format!("stratosphere/{name}/{name}.json");
            let id = program_id(self.source, &description);
            expected.insert(format!("{id:016x}"), name);
        }
        let found: Vec<String> = romfs
            .read_directory("/atmosphere/contents")
            .map(|list| {
                list.map(|item| String::from_utf8(item.unwrap().name.to_vec()).unwrap())
                    .collect()
            })
            .unwrap_or_default();
        let mut sorted = found.clone();
        sorted.sort();
        assert!(sorted.iter().eq(expected.keys()), "{found:?}");
        for (id, name) in &expected {
            let path = format!("/atmosphere/contents/{id}/exefs.nsp");
            let mut file = romfs.open(&path).unwrap();
            let mut nsp = vec![0; file.size() as usize];
            assert_eq!(file.read(&mut nsp), Ok(nsp.len()));
            self.check_module(&nsp, name, id);
        }
    }

    fn check_module(&self, nsp: &[u8], name: &str, id: &str) {
        assert_eq!(&nsp[..4], b"PFS0", "{name}");
        let count = u32_at(nsp, 4);
        let strings = 0x10 + count * 0x18;
        let data = strings + u32_at(nsp, 8);
        let files: Vec<(&[u8], &[u8])> = (0..count)
            .map(|index| {
                let entry = 0x10 + index * 0x18;
                let start = data + u64_at(nsp, entry);
                let file = &nsp[start..start + u64_at(nsp, entry + 8)];
                let text = &nsp[strings + u32_at(nsp, entry + 0x10)..];
                (text.split(|&byte| byte == 0).next().unwrap(), file)
            })
            .collect();
        assert_eq!(files.len(), 2, "{name}");
        assert_eq!((files[0].0, files[1].0), (&b"main"[..], &b"main.npdm"[..]));

        let nso = files[0].1;
        assert_eq!(&nso[..4], b"NSO0", "{name}");
        let elf = self.elf(HORIZON, name);
        for (index, load) in elf.loads.iter().enumerate().take(3) {
            let header = 0x10 + index * 0x10;
            let [offset, address, size] = [0, 4, 8].map(|field| u32_at(nso, header + field));
            let packed = u32_at(nso, 0x60 + index * 4);
            let segment = &nso[offset..offset + packed];
            let segment = if u32_at(nso, 0x0C) & (1 << index) != 0 {
                lz4(segment, size)
            } else {
                segment.to_vec()
            };
            assert_eq!(address, load.0, "{name} segment {index}");
            assert!(segment == load.2, "{name} segment {index}");
            assert_eq!(nso[0xA0 + index * 0x20..][..0x20], sha256(&segment));
        }
        let data = &elf.loads[2];
        let memory_end = elf.loads.iter().map(|load| load.0 + load.3).max().unwrap();
        assert_eq!(u32_at(nso, 0x3C), memory_end - data.0 - data.2.len());

        let npdm = files[1].1;
        assert_eq!(&npdm[..4], b"META", "{name}");
        let access = u32_at(npdm, 0x70);
        assert_eq!(&npdm[access..access + 4], b"ACI0", "{name}");
        assert_eq!(format!("{:016x}", u64_at(npdm, access + 0x10)), id);
    }

    /// The archive has the files of the folder and nothing else.
    fn check_archive(&self, archive: &Path) {
        let files = unzip(&read(archive));
        for (name, data) in &files {
            let path = self.folder.join(name);
            if name.ends_with('/') {
                assert!(path.is_dir(), "{name}");
            } else {
                assert!(read(&path) == *data, "{name}");
            }
        }
        let mut pending = vec![self.folder.to_owned()];
        while let Some(folder) = pending.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let name = path.strip_prefix(self.folder).unwrap().to_str().unwrap();
                if path.is_dir() {
                    assert!(files.contains_key(&format!("{name}/")), "{name}");
                    pending.push(path);
                } else {
                    assert!(files.contains_key(name), "{name}");
                }
            }
        }
    }

    pub fn check(&self, archive: &Path) {
        self.check_package3();
        self.check_stratosphere();
        self.check_archive(archive);
        let payload = self.folder.join("atmosphere/reboot_payload.bin");
        let fusee = self.elf(BOOT, "fusee_loader_stub").image(true);
        assert!(read(&payload) == fusee);
        assert!(read(&self.folder.join("../fusee.bin")) == fusee);
    }
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |mut crc, &byte| {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 * (crc & 1));
        }
        crc
    })
}

/// Reads a ZIP file through its central directory.
pub fn unzip(data: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let half = |at: usize| usize::from(u16::from_le_bytes(data[at..at + 2].try_into().unwrap()));
    let end = data.len() - 22;
    assert_eq!(&data[end..end + 4], b"PK\x05\x06");
    let mut at = u32_at(data, end + 16);
    let mut files = BTreeMap::new();
    for _ in 0..half(end + 10) {
        assert_eq!(&data[at..at + 4], b"PK\x01\x02");
        let [method, name_size, extra, comment] = [10, 28, 30, 32].map(|field| half(at + field));
        let [crc, packed, size, local] = [16, 20, 24, 42].map(|field| u32_at(data, at + field));
        let name = String::from_utf8(data[at + 46..at + 46 + name_size].to_vec()).unwrap();
        assert_eq!(&data[local..local + 4], b"PK\x03\x04");
        let start = local + 30 + half(local + 26) + half(local + 28);
        let content = &data[start..start + packed];
        let content = match method {
            0 => content.to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec(content).unwrap(),
            _ => panic!("{name}: unknown method {method}"),
        };
        assert_eq!(content.len(), size, "{name}");
        assert_eq!(crc32(&content) as usize, crc, "{name}");
        assert!(files.insert(name, content).is_none());
        at += 46 + name_size + extra + comment;
    }
    files
}
