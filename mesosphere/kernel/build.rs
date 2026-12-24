// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Links the program so that it can run at any address.

use std::env;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=program.ld");
    if env::var_os("CARGO_FEATURE_PROGRAM").is_none() {
        return;
    }
    let source = env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo::rustc-link-arg-bins=-T{source}/program.ld");
    // Constants with addresses are relocated too, while they can still be written.
    for option in ["-pie", "-znotext", "--fatal-warnings"] {
        println!("cargo::rustc-link-arg-bins={option}");
    }
}
