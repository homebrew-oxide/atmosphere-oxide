// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Descriptions of the registers, which GDB asks for by name.

macro_rules! document {
    ($name:literal) => {
        include_bytes!(concat!("documents/", $name))
    };
}

/// Returns a document. The first one that GDB asks for depends on the program and refers to the
/// others.
pub fn find(name: &[u8], is_64_bit: bool) -> Option<&'static [u8]> {
    Some(match name {
        b"target.xml" if is_64_bit => document!("target-aarch64.xml"),
        b"target.xml" => document!("target-arm.xml"),
        b"aarch64-core.xml" => document!("aarch64-core.xml"),
        b"aarch64-fpu.xml" => document!("aarch64-fpu.xml"),
        b"arm-core.xml" => document!("arm-core.xml"),
        b"arm-vfp.xml" => document!("arm-vfp.xml"),
        _ => return None,
    })
}
