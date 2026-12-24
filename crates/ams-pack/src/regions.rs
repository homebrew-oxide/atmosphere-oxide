// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The room that is left in the memory regions of the programs with fixed
//! addresses, from their linker scripts. The linker fails when one is too full.

use std::path::Path;

use crate::Result;
use crate::dist::{BARE, BOOT};
use crate::elf::Elf;

/// (target, program, linker script in the repository)
const PROGRAMS: [(&str, &str, &str); 10] = [
    (
        BOOT,
        "fusee_loader_stub",
        "fusee/loader/src/bin/fusee_loader_stub/program.ld",
    ),
    (BOOT, "fusee", "fusee/program/src/bin/fusee/program.ld"),
    (
        BARE,
        "exosphere_loader_stub",
        "exosphere/loader_stub/program.ld",
    ),
    (
        BARE,
        "exosphere_start",
        "exosphere/program/src/bin/exosphere_start/program.ld",
    ),
    (
        BARE,
        "exosphere_warm_start",
        "exosphere/program/src/bin/exosphere_warm_start/program.ld",
    ),
    (
        BARE,
        "exosphere",
        "exosphere/program/src/bin/exosphere/program.ld",
    ),
    (BARE, "mariko_fatal", "exosphere/mariko_fatal/program.ld"),
    (BOOT, "warmboot", "exosphere/warmboot/program.ld"),
    (BOOT, "sc7fw", "exosphere/sc7fw/program.ld"),
    (BOOT, "rebootstub", "exosphere/rebootstub/program.ld"),
];

#[derive(Debug)]
pub struct Region {
    pub program: &'static str,
    pub name: String,
    pub free: u64,
    pub size: u64,
}

/// `4K`, `0x1F00C0000` or `0xE000 - 4`.
fn value(text: &str) -> Option<u64> {
    let mut terms = text.split('-').map(|term| {
        let term = term.trim();
        let (term, unit) = match term.strip_suffix('K') {
            Some(term) => (term, 0x400),
            None => (term, 1),
        };
        let number = match term.strip_prefix("0x") {
            Some(hex) => u64::from_str_radix(hex, 16),
            None => term.parse(),
        };
        number.ok().map(|number| number * unit)
    });
    let first = terms.next()??;
    terms.try_fold(first, |left, term| left.checked_sub(term?))
}

/// The (name, origin, length) of every region of the `MEMORY` command.
fn memory(script: &str) -> impl Iterator<Item = (&str, u64, u64)> {
    script.lines().filter_map(|line| {
        let (name, rest) = line.split_once(": ORIGIN =")?;
        let (origin, length) = rest.split_once(", LENGTH =")?;
        Some((name.trim(), value(origin)?, value(length)?))
    })
}

/// The bytes at the end of a region that no section uses. A section that fills
/// the region to its end does so with zeros, which count as free.
fn free(elf: &Elf<'_>, data: &[u8], origin: u64, length: u64) -> u64 {
    const SHF_ALLOC: u64 = 2;
    const SHT_NOBITS: u32 = 8;
    let end = origin + length;
    let used = elf
        .sections
        .iter()
        .filter(|section| section.flags & SHF_ALLOC != 0)
        .filter(|section| (origin..end).contains(&section.address))
        .map(|section| {
            let mut size = section.size;
            if section.address + size == end && section.kind != SHT_NOBITS {
                let content = data
                    .get(section.offset as usize..)
                    .and_then(|rest| rest.get(..size as usize))
                    .unwrap_or_default();
                size = content
                    .iter()
                    .rposition(|&byte| byte != 0)
                    .map_or(0, |last| last as u64 + 1);
            }
            section.address + size - origin
        })
        .max()
        .unwrap_or(0);
    length.saturating_sub(used)
}

/// The regions of the programs that are built in `target`.
pub(crate) fn regions(source: &Path, target: &Path, profile: &str) -> Result<Vec<Region>> {
    let mut regions = Vec::new();
    for (triple, program, script) in PROGRAMS {
        let path = target.join(triple).join(profile).join(program);
        let (Ok(data), Ok(script)) = (
            std::fs::read(path),
            std::fs::read_to_string(source.join(script)),
        ) else {
            continue;
        };
        let elf = Elf::parse(&data)?;
        // These two only say where the parts are in the file.
        for (name, origin, length) in
            memory(&script).filter(|region| !matches!(region.0, "header" | "image"))
        {
            regions.push(Region {
                program,
                name: name.to_owned(),
                free: free(&elf, &data, origin, length),
                size: length,
            });
        }
    }
    Ok(regions)
}
