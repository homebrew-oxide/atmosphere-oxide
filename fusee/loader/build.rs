// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Links the program and gives it the compressed boot loader.
//!
//! `FUSEE_PROGRAM` is the file that `ams-pack fusee-lz4` writes. Without it the
//! program links, but it only halts.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=FUSEE_PROGRAM");
    if env::var_os("CARGO_FEATURE_PROGRAMS").is_none() {
        return;
    }

    let source = env::var("CARGO_MANIFEST_DIR").unwrap();
    let script = format!("{source}/src/bin/fusee_loader_stub/program.ld");
    println!("cargo::rerun-if-changed={script}");
    println!("cargo::rustc-link-arg-bins=-T{script}");

    let program = env::var_os("FUSEE_PROGRAM").map(|path| {
        let path = PathBuf::from(path);
        println!("cargo::rerun-if-changed={}", path.display());
        fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
    });
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(output.join("program.lz4"), program.unwrap_or_default()).unwrap();
}
