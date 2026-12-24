// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_PROGRAM").is_some() {
        let folder = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo::rerun-if-changed=thermosphere.ld");
        println!("cargo::rustc-link-arg-bins=-T{folder}/thermosphere.ld");
        println!("cargo::rustc-link-arg-bins=--nmagic");
    }
}
