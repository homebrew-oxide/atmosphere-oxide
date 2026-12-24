// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Links the programs and collects what the boot loader contains besides its
//! code.
//!
//! `FUSEE_PARTS` is the folder with `fusee_mtc_erista.bin` and
//! `fusee_mtc_mariko.bin`, the raw binaries of the programs that train the
//! memory. `AMS_KEYS` is the file with the keys, see `ams-key-input`. Without
//! them the boot loader links, but it stops with an error.

use std::path::{Path, PathBuf};
use std::{env, fs};

const PROGRAMS: [&str; 3] = ["fusee", "fusee_mtc_erista", "fusee_mtc_mariko"];

/// The memory for a training program.
const TRAINING_SIZE: usize = 0x1_4000;

const KEYS: [(&str, usize); 19] = [
    ("fusee_mariko_master_kek", 16),
    ("fusee_mariko_dev_master_kek", 16),
    ("fusee_erista_master_kek", 16),
    ("fusee_keyblob_key", 16),
    ("fusee_master_key", 16),
    ("fusee_device_key", 16),
    ("fusee_device_master_key_source_kek", 16),
    ("fusee_device_master_key_sources", 320),
    ("fusee_device_master_keks", 320),
    ("fusee_dev_device_master_keks", 320),
    ("fusee_master_keys", 368),
    ("fusee_dev_master_keys", 368),
    ("fusee_personalized_kek_kek", 16),
    ("fusee_personalized_key_kek", 16),
    ("fusee_storage_kek", 16),
    ("fusee_system_partition_keys", 32),
    ("fusee_package2_key", 16),
    ("fusee_warmboot_modulus", 256),
    ("fusee_dev_warmboot_modulus", 256),
];

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=FUSEE_PARTS");
    if env::var_os("CARGO_FEATURE_PROGRAMS").is_none() {
        return;
    }

    let source = env::var("CARGO_MANIFEST_DIR").unwrap();
    for program in PROGRAMS {
        let script = format!("{source}/src/bin/{program}/program.ld");
        println!("cargo::rerun-if-changed={script}");
        println!("cargo::rustc-link-arg-bin={program}=-T{script}");
    }

    ams_key_input::generate(&KEYS);
    let training = match env::var_os("FUSEE_PARTS").map(PathBuf::from) {
        // Upstream has another program in front of these two.
        Some(folder) => [
            vec![0; TRAINING_SIZE],
            read(&folder.join("fusee_mtc_erista.bin")),
            read(&folder.join("fusee_mtc_mariko.bin")),
        ]
        .concat(),
        None => Vec::new(),
    };
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(output.join("training.bin"), training).unwrap();
}

fn read(path: &Path) -> Vec<u8> {
    println!("cargo::rerun-if-changed={}", path.display());
    let mut program = fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    assert!(
        program.len() <= TRAINING_SIZE,
        "{} is too big",
        path.display()
    );
    program.resize(TRAINING_SIZE, 0);
    program
}
