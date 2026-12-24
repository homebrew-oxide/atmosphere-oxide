// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The commands of the program.

use std::path::Path;

use crate::elf::Elf;
use crate::{Descriptor, Error, Result, kip, npdm, nso, nsp, pfs0, read, romfs, write};

/// The commands and what they take.
pub const USAGE: &str = "\
  kip <elf> <json> <out> [--unpacked]      KIP1, with --unpacked not compressed
  nsp <elf> <json> <out>                   exefs.nsp of a system module
  kip-flat <kip> <out> <caps-out>          memory image of a KIP, like kip1converter
  nso <elf> <out> [--name <module>]        NSO0
  npdm <json> <out>                        NPDM
  pfs0 <folder> <out>                      PFS0
  romfs <folder> <out>                     RomFS image
  bin <elf> <out> [--bss]                  raw binary, like objcopy -O binary";

/// Takes `--name value` out of the arguments.
pub fn option(arguments: &mut Vec<String>, name: &str) -> Result<Option<String>> {
    let Some(at) = arguments.iter().position(|argument| argument == name) else {
        return Ok(None);
    };
    if at + 1 == arguments.len() {
        return Err(Error::new(format!("{name} needs a value")));
    }
    let value = arguments.remove(at + 1);
    arguments.remove(at);
    Ok(Some(value))
}

/// Takes `--name` out of the arguments.
pub fn switch(arguments: &mut Vec<String>, name: &str) -> bool {
    let at = arguments.iter().position(|argument| argument == name);
    if let Some(at) = at {
        arguments.remove(at);
    }
    at.is_some()
}

fn descriptor(path: &str) -> Result<Descriptor> {
    Descriptor::parse(&read(Path::new(path))?)
}

fn warn(warnings: &[String]) {
    for warning in warnings {
        eprintln!("warning: {warning}");
    }
}

/// Does what the arguments say, which come after the name of the program.
pub fn run(mut arguments: Vec<String>) -> Result<()> {
    if arguments.is_empty() {
        return Err(Error::new(usage()));
    }
    let command = arguments.remove(0);
    let unpacked = command == "kip" && switch(&mut arguments, "--unpacked");
    let zeroed = command == "bin" && switch(&mut arguments, "--bss");
    let name = if command == "nso" {
        option(&mut arguments, "--name")?
    } else {
        None
    };

    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let file = |path: &str| read(Path::new(path));
    let save = |path: &str, data: &[u8]| write(Path::new(path), data);
    match (command.as_str(), arguments.as_slice()) {
        ("kip", [elf, json, out]) => {
            let (elf, descriptor) = (file(elf)?, descriptor(json)?);
            let mut kip = kip::from_elf(&elf, &descriptor)?;
            if unpacked {
                kip = kip::unpack(&kip)?;
            }
            save(out, &kip)?;
            warn(&kip::warnings(&elf, &descriptor)?);
            Ok(())
        }
        ("nsp", [elf, json, out]) => {
            let (elf, descriptor) = (file(elf)?, descriptor(json)?);
            save(out, &nsp::from_elf(&elf, &descriptor)?)?;
            warn(&nsp::warnings(&elf, &descriptor)?);
            Ok(())
        }
        ("kip-flat", [kip, out, capabilities_out]) => {
            let (image, capabilities) = kip::flatten(&file(kip)?)?;
            save(out, &image)?;
            save(capabilities_out, &capabilities)
        }
        ("nso", [elf, out]) => save(out, &nso::from_elf(&file(elf)?, name.as_deref())?),
        ("npdm", [json, out]) => save(out, &npdm::from_descriptor(&descriptor(json)?)?),
        ("pfs0", [folder, out]) => save(out, &pfs0::from_directory(Path::new(folder))?),
        ("romfs", [folder, out]) => save(
            out,
            &romfs::Tree::from_directory(Path::new(folder))?.build()?,
        ),
        ("bin", [elf, out]) => save(out, &Elf::parse(&file(elf)?)?.raw_binary(zeroed)?),
        _ => Err(Error::new(usage())),
    }
}

fn usage() -> String {
    format!("usage: ams-pack <command>\n{USAGE}")
}
