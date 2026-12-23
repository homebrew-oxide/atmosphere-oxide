// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the answers of the secure monitor mean.

use ams_emummc_api::Emummc;
use ams_spl::smc::{EmummcPaths, Registers, SecureMonitor};

const MAGIC: u64 = 0x3053_4645;
const PARTITION: u64 = 1 << 32;
const FILE: u64 = 2 << 32;

struct Monitor {
    status: u64,
    config: [u64; 2],
    file_path: &'static [u8],
    nintendo_path: &'static [u8],
}

impl SecureMonitor for Monitor {
    unsafe fn call(&self, registers: &mut Registers) {
        let [function, storage, paths, ..] = *registers;
        assert_eq!((function, storage), (0xF000_0404, 0));
        assert_eq!(paths % 0x1000, 0);
        let paths = std::ptr::with_exposed_provenance_mut::<EmummcPaths>(paths as usize);
        // SAFETY: The caller waits for the reply and passes the address of its paths.
        let paths = unsafe { &mut *paths };
        paths.file_path[..self.file_path.len()].copy_from_slice(self.file_path);
        paths.nintendo_path[..self.nintendo_path.len()].copy_from_slice(self.nintendo_path);
        *registers = [self.status, self.config[0], self.config[1], 0, 0, 0, 0, 0];
    }
}

fn monitor(magic_and_storage: u64) -> Monitor {
    Monitor {
        status: 0,
        config: [magic_and_storage, 0x7_0000_1A2B],
        file_path: b"",
        nintendo_path: b"",
    }
}

fn read(monitor: &Monitor) -> Option<Emummc> {
    Emummc::read(monitor, &mut { EmummcPaths::EMPTY })
}

#[test]
fn the_emmc_of_the_console_has_no_paths() {
    for config in [0, MAGIC, FILE, PARTITION, (MAGIC + 1) | FILE] {
        assert!(read(&monitor(config)).is_none());
    }
}

#[test]
fn a_partition_has_a_default_folder() {
    let emummc = read(&monitor(MAGIC | PARTITION)).unwrap();
    assert_eq!(emummc.id(), 0x1A2B);
    assert_eq!(emummc.nintendo_path(), b"/emummc/Nintendo_1a2b");
    assert_eq!(emummc.file_path(), None);
}

#[test]
fn paths_are_absolute_and_normalized() {
    let emummc = read(&Monitor {
        file_path: b"emuMMC//SD00/./x/..",
        nintendo_path: b"/emuMMC/SD00/Nintendo/",
        ..monitor(MAGIC | FILE)
    })
    .unwrap();
    assert_eq!(emummc.file_path(), Some(&b"/emuMMC/SD00"[..]));
    assert_eq!(emummc.nintendo_path(), b"/emuMMC/SD00/Nintendo");
}

#[test]
fn long_paths_are_cut() {
    let emummc = read(&Monitor {
        nintendo_path: &[b'a'; 0x80],
        ..monitor(MAGIC | PARTITION)
    })
    .unwrap();
    assert_eq!(emummc.nintendo_path().len(), 0x7F);
}

#[test]
#[should_panic(expected = "unexpected error")]
fn an_old_monitor_is_an_error() {
    read(&Monitor {
        status: 1,
        ..monitor(0)
    });
}
