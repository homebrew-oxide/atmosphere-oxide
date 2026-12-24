// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The command line of the packaging tool.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ams_pack::package3::{self, Parts, Versions};
use ams_pack::{
    Descriptor, Error, Result, dist, elf::Elf, image, keys, kip, npdm, nro, nso, nsp, pfs0, read,
    release, romfs, splash, write,
};

const USAGE: &str = "\
usage: ams-pack <command>
  build <out> --keys <file> --tsec-keygen <file>
       [--target-dir <cargo target folder>] [--splash <file>] [--revision <hex>]
       [--debug] [--allow-missing] [--variant release|debug|audit]
                                           builds every program and writes the release;
                                           --debug adds the archive of the ELF files
  kip <elf> <json> <out> [--unpacked]      KIP1, with --unpacked for package3
  nsp <elf> <json> <out>                   exefs.nsp of a system module
  kip-flat <kip> <out> <caps-out>          memory image of a KIP, like kip1converter
  nso <elf> <out> [--name <module>]        NSO0
  nro <elf> <out> [--title <t> --author <a> --version <v>] [--icon <file>] [--romfs <folder>]
  npdm <json> <out>                        NPDM
  pfs0 <folder> <out>                      PFS0
  romfs <folder> <out>                     RomFS image
  bin <elf> <out> [--bss]                  raw binary, like objcopy -O binary
  fusee-lz4 <program.bin> <out>            the payload of the fusee loader stub
  split-exosphere <program.bin> <folder>   boot_code.lz4 and program.lz4
  exosphere <loader_stub.bin> <out>        exosphere.bin
  mesosphere <kernel_ldr.bin> <kernel.bin> <out> [<kip>...]
  package3 <folder> <out> [--revision <hex>]
  splash <picture.bmp> <package3>          puts a boot screen into package3
  keys --from <Atmosphere source folder> <out>
                                           the file for AMS_KEYS
  dist <out> --target <cargo target folder> --tsec-keygen <file>
       [--source <repository>] [--profile release] [--splash <file>] [--revision <hex>]
       [--debug] [--allow-missing]         the release from programs that are built";

/// Takes `--name value` out of the arguments.
fn option(arguments: &mut Vec<String>, name: &str) -> Result<Option<String>> {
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

fn switch(arguments: &mut Vec<String>, name: &str) -> bool {
    let at = arguments.iter().position(|argument| argument == name);
    if let Some(at) = at {
        arguments.remove(at);
    }
    at.is_some()
}

/// The first eight digits of a commit.
fn revision(arguments: &mut Vec<String>) -> Result<u32> {
    let Some(text) = option(arguments, "--revision")? else {
        return Ok(0);
    };
    u32::from_str_radix(text.get(..8).unwrap_or(&text), 16)
        .map_err(|_| Error::new("the revision is not hexadecimal"))
}

fn descriptor(path: &str) -> Result<Descriptor> {
    Descriptor::parse(&read(Path::new(path))?)
}

fn warn(warnings: &[String]) {
    for warning in warnings {
        eprintln!("warning: {warning}");
    }
}

fn package3_from(folder: &Path, revision: u32) -> Result<Vec<u8>> {
    let part = |name: &str| read(&folder.join(name));
    let kips = [
        "loader.kip",
        "ncm.kip",
        "pm.kip",
        "sm.kip",
        "boot.kip",
        "spl.kip",
        "ams_mitm.kip",
    ]
    .map(part)
    .into_iter()
    .collect::<Result<Vec<_>>>()?;
    let splash = folder.join("splash.bin");
    let splash = splash.is_file().then(|| read(&splash)).transpose()?;
    package3::build(
        &Parts {
            warmboot: &part("warmboot.bin")?,
            tsec_keygen: &part("tsec_keygen.bin")?,
            mariko_fatal: &part("mariko_fatal.bin")?,
            fusee_program: &part("fusee-program.bin")?,
            exosphere: &part("exosphere.bin")?,
            mesosphere: &part("mesosphere.bin")?,
            emummc: &part("emummc_unpacked.kip")?,
            kips: std::array::from_fn(|index| kips[index].as_slice()),
            splash: splash.as_deref(),
            fusee: &part("fusee.bin")?,
            reboot_stub: &part("rebootstub.bin")?,
        },
        &Versions::new(revision),
    )
}

fn print_release(release: &dist::Release) {
    for (name, size, limit) in &release.sizes {
        println!("{name}: {size:#x} of {limit:#x} bytes");
    }
    for region in &release.regions {
        println!(
            "{} {}: {:#x} of {:#x} bytes free",
            region.program, region.name, region.free, region.size
        );
    }
    println!("{}", release.folder.display());
    println!("{}", release.archive.display());
    if let Some(archive) = &release.debug_archive {
        println!("{}", archive.display());
    }
    if !release.missing.is_empty() {
        eprintln!(
            "INCOMPLETE release, not for a console. missing: {}",
            release.missing.join(", ")
        );
    }
}

fn run(mut arguments: Vec<String>) -> Result<()> {
    if arguments.is_empty() {
        return Err(Error::new(USAGE));
    }
    let command = arguments.remove(0);
    let unpacked = command == "kip" && switch(&mut arguments, "--unpacked");
    let zeroed = command == "bin" && switch(&mut arguments, "--bss");
    let name = if command == "nso" {
        option(&mut arguments, "--name")?
    } else {
        None
    };
    let (mut control, mut icon, mut assets) = (None, None, None);
    if command == "nro" {
        let title = option(&mut arguments, "--title")?;
        let author = option(&mut arguments, "--author")?;
        let version = option(&mut arguments, "--version")?;
        control = match (title, author, version) {
            (None, None, None) => None,
            (Some(title), Some(author), Some(version)) => Some((title, author, version)),
            _ => return Err(Error::new("--title, --author and --version go together")),
        };
        icon = option(&mut arguments, "--icon")?;
        assets = option(&mut arguments, "--romfs")?;
    }
    let mut original = None;
    if command == "keys" {
        original = option(&mut arguments, "--from")?;
    }
    let revision = if command == "package3" {
        revision(&mut arguments)?
    } else {
        0
    };
    let (mut inputs, mut build) = (None, None);
    let repository = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    if command == "build" {
        let target = option(&mut arguments, "--target-dir")?
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from));
        build = Some(release::Options {
            repository: repository.into(),
            target: target.unwrap_or_else(|| Path::new(repository).join("target")),
            keys: option(&mut arguments, "--keys")?.map(PathBuf::from),
            tsec_keygen: option(&mut arguments, "--tsec-keygen")?.map(PathBuf::from),
            splash: option(&mut arguments, "--splash")?.map(PathBuf::from),
            revision: option(&mut arguments, "--revision")?,
            allow_missing: switch(&mut arguments, "--allow-missing"),
            debug: switch(&mut arguments, "--debug"),
            assertions: match option(&mut arguments, "--variant")?.as_deref() {
                None | Some("release") => false,
                // Upstream's audit build adds checks that have no counterpart here.
                Some("debug" | "audit") => true,
                Some(variant) => {
                    return Err(Error::new(format!("unknown variant {variant}")));
                }
            },
        });
    }
    if command == "dist" {
        let revision = self::revision(&mut arguments)?;
        inputs = Some(dist::Inputs {
            source: option(&mut arguments, "--source")?
                .map_or_else(|| PathBuf::from(repository), PathBuf::from),
            target: option(&mut arguments, "--target")?
                .ok_or_else(|| Error::new("dist needs --target"))?
                .into(),
            profile: option(&mut arguments, "--profile")?.unwrap_or_else(|| "release".to_owned()),
            tsec_keygen: option(&mut arguments, "--tsec-keygen")?.map(PathBuf::from),
            splash: option(&mut arguments, "--splash")?.map(PathBuf::from),
            revision,
            revision_name: format!("{revision:08x}"),
            allow_missing: switch(&mut arguments, "--allow-missing"),
            debug: switch(&mut arguments, "--debug"),
        });
    }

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
        ("nro", [elf, out]) => {
            let control = control
                .as_ref()
                .map(|(title, author, version)| nro::Control {
                    title,
                    author,
                    version,
                });
            let assets = assets
                .map(|folder| romfs::Tree::from_directory(Path::new(&folder))?.build())
                .transpose()?;
            let icon = icon.as_deref().map(file).transpose()?;
            let assets = nro::Assets {
                icon: icon.as_deref().unwrap_or_default(),
                control,
                romfs: assets.as_deref().unwrap_or_default(),
            };
            save(out, &nro::from_elf(&file(elf)?, &assets)?)
        }
        ("npdm", [json, out]) => save(out, &npdm::from_descriptor(&descriptor(json)?)?),
        ("pfs0", [folder, out]) => save(out, &pfs0::from_directory(Path::new(folder))?),
        ("romfs", [folder, out]) => save(
            out,
            &romfs::Tree::from_directory(Path::new(folder))?.build()?,
        ),
        ("bin", [elf, out]) => save(out, &Elf::parse(&file(elf)?)?.raw_binary(zeroed)?),
        ("fusee-lz4", [program, out]) => save(out, &image::fusee_lz4(&file(program)?)?),
        ("split-exosphere", [program, folder]) => {
            let (boot_code, rest) = image::split_exosphere(&file(program)?)?;
            write(&Path::new(folder).join("boot_code.lz4"), &boot_code)?;
            write(&Path::new(folder).join("program.lz4"), &rest)
        }
        ("exosphere", [stub, out]) => save(out, &image::exosphere(&file(stub)?)),
        ("mesosphere", [kernel_loader, kernel, out, kips @ ..]) => {
            let kips = kips
                .iter()
                .map(|kip| file(kip))
                .collect::<Result<Vec<_>>>()?;
            let kips: Vec<&[u8]> = kips.iter().map(Vec::as_slice).collect();
            let image = image::mesosphere(&file(kernel_loader)?, &file(kernel)?, &kips)?;
            save(out, &image)
        }
        ("package3", [folder, out]) => save(out, &package3_from(Path::new(folder), revision)?),
        ("splash", [picture, package3]) => {
            let mut contents = file(package3)?;
            splash::insert(&mut contents, &file(picture)?)?;
            save(package3, &contents)
        }
        ("keys", [out]) => {
            let original = original.ok_or_else(|| Error::new("keys needs --from"))?;
            let source = |path: &str| {
                String::from_utf8(read(&Path::new(&original).join(path))?)
                    .map_err(|_| Error::new(format!("{path} is not text")))
            };
            save(out, keys::collect(source)?.as_bytes())
        }
        ("build", [out]) => {
            let options = build.expect("set for this command");
            print_release(&release::build(&options, Path::new(out))?);
            Ok(())
        }
        ("dist", [out]) => {
            let inputs = inputs.expect("set for this command");
            print_release(&dist::dist(&inputs, Path::new(out))?);
            Ok(())
        }
        _ => Err(Error::new(USAGE)),
    }
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
