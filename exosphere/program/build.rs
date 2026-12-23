// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Links the programs and collects what the monitor contains besides its code.
//!
//! `EXOSPHERE_PARTS` is the folder with the raw binaries of the other programs
//! that are a part of the monitor. `AMS_KEYS` is the file with the keys, see
//! `ams-key-input`. Without them the monitor links, but it does not boot.

use std::path::{Path, PathBuf};
use std::{env, fs};

const PROGRAMS: [&str; 3] = ["exosphere", "exosphere_start", "exosphere_warm_start"];

const PARTS: [&str; 4] = ["start.bin", "warm_start.bin", "sc7fw.bin", "rebootstub.bin"];

const KEYS: [(&str, usize); 22] = [
    ("exosphere_boot_config_modulus", 256),
    ("exosphere_package2_modulus_dev", 256),
    ("exosphere_package2_modulus_prod", 256),
    ("exosphere_package2_key_source", 16),
    ("exosphere_master_key_source", 16),
    ("exosphere_device_master_key_source_kek_source", 16),
    ("exosphere_mariko_master_kek_source_dev", 16),
    ("exosphere_mariko_master_kek_source_prod", 16),
    ("exosphere_master_key_vectors_dev", 368),
    ("exosphere_master_key_vectors_prod", 368),
    ("exosphere_device_master_key_source_sources", 320),
    ("exosphere_device_master_kek_sources_dev", 320),
    ("exosphere_device_master_kek_sources_prod", 320),
    ("exosphere_seal_key_sources", 112),
    ("exosphere_key_type_sources", 64),
    ("exosphere_seal_key_masks", 112),
    ("exosphere_calibration_key_source", 16),
    ("exosphere_es_common_key_sources", 48),
    ("exosphere_es_seal_key_source", 16),
    ("exosphere_secure_data_source", 16),
    ("exosphere_secure_data_counters", 48),
    ("exosphere_secure_data_tweaks", 48),
];

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=EXOSPHERE_PARTS");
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
    let folder = env::var_os("EXOSPHERE_PARTS").map(PathBuf::from);
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for part in PARTS {
        let content = folder.as_deref().map(|folder| read(&folder.join(part)));
        fs::write(output.join(part), content.unwrap_or_default()).unwrap();
    }
}

fn read(path: &Path) -> Vec<u8> {
    println!("cargo::rerun-if-changed={}", path.display());
    fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}
