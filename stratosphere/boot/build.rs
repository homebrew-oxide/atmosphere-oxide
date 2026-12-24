// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Collects what the program contains besides its code.
//!
//! `AMS_FUSEE` is the path of `fusee.bin`, which reboots start. `AMS_KEYS` is the file with the
//! keys, see `ams-key-input`. Without them the program links, but it stops at once.

use std::path::Path;
use std::{env, fs};

/// The internal memory of the processor has no room for more.
const MAX_SIZE: usize = 0x2_4000;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=AMS_FUSEE");
    ams_key_input::generate(&[("updater_custom_public_key", 256)]);

    let payload = env::var_os("AMS_FUSEE").map(|path| read(Path::new(&path)));
    let output = env::var_os("OUT_DIR").unwrap();
    fs::write(
        Path::new(&output).join("fusee.bin"),
        payload.unwrap_or_default(),
    )
    .unwrap();
}

fn read(path: &Path) -> Vec<u8> {
    println!("cargo::rerun-if-changed={}", path.display());
    let payload = fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let size = payload.len();
    assert!(
        (1..=MAX_SIZE).contains(&size),
        "{}: {size} bytes",
        path.display()
    );
    payload
}
