// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

//! Compiles the shaders into the RomFS folder, with `uam` from devkitPro.
//!
//! The folder is next to the manifest and not in the output folder of the build, because the tools
//! that make the NRO file have to find it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

fn main() {
    println!("cargo::rerun-if-changed=nanovg/shaders");
    println!("cargo::rerun-if-changed=romfs/shaders");
    println!("cargo::rerun-if-env-changed=DEVKITPRO");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("horizon") {
        return;
    }
    let devkitpro = env::var_os("DEVKITPRO").map_or_else(|| "/opt/devkitpro".into(), PathBuf::from);
    let compiler = devkitpro.join("tools/bin/uam");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::create_dir_all("romfs/shaders").unwrap();
    for (stage, name) in [("vert", "fill_vsh"), ("frag", "fill_aa_fsh")] {
        let file = format!("{name}.dksh");
        let output = out_dir.join(&file);
        let status = Command::new(&compiler)
            .arg(format!("--stage={stage}"))
            .arg("--out")
            .arg(&output)
            .arg(format!("nanovg/shaders/{name}.glsl"))
            .status()
            .unwrap_or_else(|error| panic!("cannot run {}: {error}", compiler.display()));
        assert!(status.success(), "{name}.glsl has an error");

        // A newer file would start the next build again.
        let shader = fs::read(&output).unwrap();
        let target = Path::new("romfs/shaders").join(&file);
        if fs::read(&target).ok().as_ref() != Some(&shader) {
            fs::write(&target, shader).unwrap();
        }
    }
}
