// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Links the program and collects the images that it unpacks.
//!
//! `EXOSPHERE_PARTS` is the folder with `boot_code.lz4` and `program.lz4`.
//! Without them the program links, but it only restarts the console.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=EXOSPHERE_PARTS");
    if env::var_os("CARGO_FEATURE_PROGRAM").is_none() {
        return;
    }
    let source = env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo::rerun-if-changed=program.ld");
    println!("cargo::rustc-link-arg-bins=-T{source}/program.ld");

    let folder = env::var_os("EXOSPHERE_PARTS").map(PathBuf::from);
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for image in ["boot_code.lz4", "program.lz4"] {
        let content = folder.as_ref().map(|folder| {
            let path = folder.join(image);
            println!("cargo::rerun-if-changed={}", path.display());
            fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        });
        fs::write(output.join(image), content.unwrap_or_default()).unwrap();
    }
}
