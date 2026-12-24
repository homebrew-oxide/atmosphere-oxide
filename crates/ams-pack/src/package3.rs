// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! `package3`, everything that fusee loads, like `build_package3.py`.

use ams_common::Version;
use ams_crypto::sha256;

use crate::image::training_overlays;
use crate::{Error, Result, put_u32, u32_of};

pub(crate) const SIZE: usize = 0x80_0000;
const HEADER: usize = 0x800;
const CONTENTS: usize = 0x40;
const KIP_METAS: usize = 0x400;
const KIPS: usize = 0x10_0000;
const KIPS_END: usize = 0x40_0000;
pub(crate) const SPLASH: usize = 0x40_0000;
pub(crate) const SPLASH_SIZE: usize = 0x3C_0000;
const PADDING: u8 = 0xCC;
/// The order of the initial processes, with their names in the header.
pub const KIP_NAMES: [&str; 7] = [
    "Loader",
    "NCM",
    "ProcessManager",
    "sm",
    "boot",
    "spl",
    "ams_mitm",
];

/// The parts of the file.
#[derive(Clone, Copy, Debug)]
pub struct Parts<'a> {
    pub warmboot: &'a [u8],
    /// Falcon code of the console vendor, which the builder has to provide.
    pub tsec_keygen: &'a [u8],
    pub mariko_fatal: &'a [u8],
    /// The raw binary of the fusee program, for its overlays.
    pub fusee_program: &'a [u8],
    pub exosphere: &'a [u8],
    pub mesosphere: &'a [u8],
    /// The unpacked KIP of the emuMMC program.
    pub emummc: &'a [u8],
    /// In the order of [`KIP_NAMES`].
    pub kips: [&'a [u8]; 7],
    /// The picture of the boot screen. It is black without one.
    pub splash: Option<&'a [u8]>,
    pub fusee: &'a [u8],
    pub reboot_stub: &'a [u8],
}

#[derive(Clone, Copy, Debug)]
pub struct Versions {
    pub release: Version,
    pub supported: Version,
    /// The first eight digits of the commit.
    pub revision: u32,
}

impl Versions {
    pub fn new(revision: u32) -> Self {
        Self {
            release: ams_common::RELEASE_VERSION,
            supported: ams_common::SUPPORTED_HOS_VERSION,
            revision,
        }
    }
}

/// Copies a part to its place, which it must fit into.
fn place(out: &mut [u8], offset: usize, limit: usize, name: &str, data: &[u8]) -> Result<()> {
    if data.len() > limit {
        return Err(Error::new(format!(
            "{name} has {:#x} bytes, but only {limit:#x} fit",
            data.len()
        )));
    }
    out[offset..offset + data.len()].copy_from_slice(data);
    out[offset + data.len()..offset + limit].fill(0);
    Ok(())
}

fn content(
    out: &mut [u8],
    index: usize,
    offset: usize,
    size: usize,
    kind: u8,
    name: &str,
) -> Result<()> {
    let at = CONTENTS + index * 0x20;
    put_u32(out, at, u32_of(offset)?);
    put_u32(out, at + 4, u32_of(size)?);
    out[at + 8..at + 12].copy_from_slice(&[kind, 0, 0, 0]);
    out[at + 0x10..at + 0x20].fill(0);
    out[at + 0x10..at + 0x10 + name.len()].copy_from_slice(name.as_bytes());
    Ok(())
}

fn kip_meta(out: &mut [u8], index: usize, offset: usize, kip: &[u8]) -> Result<()> {
    let id = kip
        .get(0x10..0x18)
        .filter(|_| kip.starts_with(b"KIP1"))
        .ok_or_else(|| Error::new("an initial process is not a KIP1 file"))?;
    let at = KIP_METAS + index * 0x30;
    out[at..at + 8].copy_from_slice(id);
    put_u32(out, at + 8, u32_of(offset - KIPS)?);
    put_u32(out, at + 12, u32_of(kip.len())?);
    out[at + 16..at + 0x30].copy_from_slice(&sha256(kip));
    Ok(())
}

pub fn build(parts: &Parts<'_>, versions: &Versions) -> Result<Vec<u8>> {
    let mut out = vec![PADDING; SIZE];
    out[..4].copy_from_slice(b"PK31");
    put_u32(&mut out, 0x04, 0x20);
    put_u32(&mut out, 0x08, 0);
    put_u32(&mut out, 0x0C, u32_of(parts.mesosphere.len())?);
    put_u32(&mut out, 0x10, u32_of(KIP_NAMES.len())?);
    // The older header of the same file.
    out[0x20..0x24].copy_from_slice(b"FSS0");
    put_u32(&mut out, 0x24, u32_of(SIZE)?);
    put_u32(&mut out, 0x2C, u32_of(CONTENTS)?);
    put_u32(&mut out, 0x30, u32_of(8 + KIP_NAMES.len())?);
    for (offset, version) in [(0x34, versions.supported), (0x38, versions.release)] {
        out[offset..offset + 4].copy_from_slice(&[0, version.micro, version.minor, version.major]);
    }
    put_u32(&mut out, 0x3C, versions.revision);

    // (offset, size, kind, name) of the parts that have a fixed place.
    for (index, (offset, size, kind, name)) in [
        (0x800, parts.warmboot.len(), 2, "warmboot"),
        (0x2000, parts.tsec_keygen.len(), 12, "tsec_keygen"),
        (0x4000, parts.mariko_fatal.len(), 11, "exosphere_fatal"),
        (0x48000, parts.exosphere.len(), 1, "exosphere"),
        (0x56000, parts.mesosphere.len(), 10, "mesosphere"),
        (0x7C_0000, parts.fusee.len(), 0, "fusee"),
        (0x7E_0000, parts.reboot_stub.len(), 3, "rebootstub"),
        (KIPS, parts.emummc.len(), 8, "emummc"),
    ]
    .into_iter()
    .enumerate()
    {
        content(&mut out, index, offset, size, kind, name)?;
    }

    place(&mut out, HEADER, 0x1800, "warmboot", parts.warmboot)?;
    place(&mut out, 0x2000, 0x2000, "tsec_keygen", parts.tsec_keygen)?;
    place(
        &mut out,
        0x4000,
        0x1C000,
        "mariko_fatal",
        parts.mariko_fatal,
    )?;
    let [erista, mariko] = training_overlays(parts.fusee_program)?;
    out[0x20000..0x34000].copy_from_slice(&erista);
    out[0x34000..0x48000].copy_from_slice(&mariko);
    place(&mut out, 0x48000, 0xE000, "exosphere", parts.exosphere)?;
    place(&mut out, 0x56000, 0xAA000, "mesosphere", parts.mesosphere)?;

    let mut offset = KIPS;
    let all =
        std::iter::once(("emummc", parts.emummc)).chain(KIP_NAMES.into_iter().zip(parts.kips));
    for (index, (name, kip)) in all.enumerate() {
        if kip.len() > KIPS_END - offset {
            return Err(Error::new("the initial processes do not fit into 3 MiB"));
        }
        out[offset..offset + kip.len()].copy_from_slice(kip);
        kip_meta(&mut out, index, offset, kip)?;
        if index > 0 {
            content(&mut out, 7 + index, offset, kip.len(), 6, name)?;
        }
        offset = (offset + kip.len()).next_multiple_of(0x10);
    }

    match parts.splash {
        Some(splash) if splash.len() != SPLASH_SIZE => {
            return Err(Error::new(format!(
                "the boot screen must have {SPLASH_SIZE:#x} bytes"
            )));
        }
        Some(splash) => out[SPLASH..SPLASH + SPLASH_SIZE].copy_from_slice(splash),
        None => out[SPLASH..SPLASH + SPLASH_SIZE].fill(0),
    }
    place(&mut out, 0x7C_0000, 0x20000, "fusee", parts.fusee)?;
    place(&mut out, 0x7E_0000, 0x1000, "rebootstub", parts.reboot_stub)?;
    Ok(out)
}
