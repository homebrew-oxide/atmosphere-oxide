// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    // The linker script of the target has no names for these places.
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "horizon") {
        for (name, section) in [("rodata", ".rodata"), ("data", ".data")] {
            println!("cargo::rustc-link-arg-bins=--defsym=__{name}_start=ADDR({section})");
        }
    }
}
