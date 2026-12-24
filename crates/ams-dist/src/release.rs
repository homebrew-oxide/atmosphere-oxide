// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Builds every program with cargo and packs the release, like
//! `make dist-no-debug`.
//!
//! Some programs carry others in them, so the secure monitor and the boot
//! loader take several cargo calls. The parts between two calls go to a folder
//! in the target folder, and its path to the build scripts in a variable.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ams_pack::{Error, Result, elf::Elf, read, write};

use crate::dist::{self, Inputs, Release};
use crate::{image, keys, package3};

const EXOSPHERE_PARTS: &str = "EXOSPHERE_PARTS";
const FUSEE_PARTS: &str = "FUSEE_PARTS";
const FUSEE_PROGRAM: &str = "FUSEE_PROGRAM";
/// The finished `fusee.bin`, which `boot` carries to install updates.
const AMS_FUSEE: &str = "AMS_FUSEE";
/// The commit that the programs report, named like upstream names it, and its
/// number, which the monitor hands out.
const GIT_REVISION: &str = "ATMOSPHERE_GIT_REVISION";
const GIT_HASH: &str = "ATMOSPHERE_GIT_HASH";
/// What the secure monitor loader stub takes.
const PACKED_PARTS: [&str; 2] = ["boot_code.lz4", "program.lz4"];

/// What to build from.
#[derive(Debug)]
pub struct Options {
    /// The root of this repository.
    pub repository: PathBuf,
    /// The target folder of cargo.
    pub target: PathBuf,
    pub keys: Option<PathBuf>,
    pub tsec_keygen: Option<PathBuf>,
    pub splash: Option<PathBuf>,
    /// The commit, if it is not that of the repository.
    pub revision: Option<String>,
    /// Makes a release without the programs that are not there.
    pub allow_missing: bool,
    /// Also writes the archive with the ELF files.
    pub debug: bool,
    /// Builds with the debug assertions of this code, like `nx_debug` of
    /// upstream. Programs with assertions also have logs.
    pub assertions: bool,
}

/// Reads the inputs that are not in the repository, before anything is built.
fn check_inputs(options: &Options) -> Result<(PathBuf, PathBuf)> {
    let keys = options.keys.as_deref().ok_or_else(|| {
        Error::new(
            "the key file is missing: make one with `ams-pack keys --from <Atmosphere source \
             folder> <file>` and give it with --keys <file>",
        )
    })?;
    let tsec_keygen = options.tsec_keygen.as_deref().ok_or_else(|| {
        Error::new(
            "tsec_keygen.bin is missing: it is firmware of the console that this repository does \
             not have, so take fusee/program/tsec_keygen/tsec_keygen.bin of the Atmosphere source \
             folder and give it with --tsec-keygen <file>",
        )
    })?;
    let text = String::from_utf8(read(keys)?)
        .map_err(|_| Error::new(format!("{} is not text", keys.display())))?;
    keys::check(&text).map_err(|error| Error::new(format!("{}: {error}", keys.display())))?;
    let size = read(tsec_keygen)?.len();
    if size == 0 || size > package3::TSEC_KEYGEN_LIMIT {
        return Err(Error::new(format!(
            "{} has {size:#x} bytes, but tsec_keygen.bin has at most {:#x}",
            tsec_keygen.display(),
            package3::TSEC_KEYGEN_LIMIT
        )));
    }
    // Build scripts run in the folder of their package.
    let absolute = |path: &Path| {
        std::path::absolute(path)
            .map_err(|error| Error::new(format!("{}: {error}", path.display())))
    };
    Ok((absolute(keys)?, absolute(tsec_keygen)?))
}

/// Leaves out the checks of the compiler and of the standard library that the
/// debug assertions switch on. Upstream does not have them, and the small
/// programs have no room for them. The flags are added to those of the aliases.
const ASSERTION_OPTIONS: [&str; 10] = [
    "--config",
    "profile.release.package.core.debug-assertions=false",
    "--config",
    "profile.release.overflow-checks=false",
    "--config",
    "target.thumbv4t-none-eabi.rustflags=['-Zub-checks=no']",
    "--config",
    "target.aarch64-unknown-none-softfloat.rustflags=['-Zub-checks=no']",
    "--config",
    "target.aarch64-nintendo-switch-freestanding.rustflags=['-Zub-checks=no']",
];

struct Cargo<'a> {
    repository: &'a Path,
    target: PathBuf,
    /// Whether the debug assertions are on, which needs [`ASSERTION_OPTIONS`].
    assertions: bool,
    /// Variables of the build scripts, which grow from call to call.
    variables: Vec<(&'static str, OsString)>,
}

impl Cargo<'_> {
    fn command(&self) -> Command {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut command = Command::new(cargo);
        command.current_dir(self.repository);
        for name in [
            "AMS_KEYS",
            EXOSPHERE_PARTS,
            FUSEE_PARTS,
            FUSEE_PROGRAM,
            AMS_FUSEE,
            GIT_REVISION,
            GIT_HASH,
        ] {
            command.env_remove(name);
        }
        command.envs(self.variables.iter().map(|(name, value)| (name, value)));
        command
    }

    fn no_cargo(&self, error: &std::io::Error) -> Error {
        Error::new(format!(
            "cannot run cargo in {}: {error}",
            self.repository.display()
        ))
    }

    /// The names of the programs that the workspace has.
    fn programs(&self) -> Result<BTreeSet<String>> {
        let output = self
            .command()
            .args(["metadata", "--no-deps", "--format-version", "1"])
            .stderr(Stdio::inherit())
            .output()
            .map_err(|error| self.no_cargo(&error))?;
        if !output.status.success() {
            return Err(Error::new("cargo metadata failed"));
        }
        let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)
            .map_err(|error| Error::new(format!("cargo metadata: {error}")))?;
        let targets = metadata["packages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|package| package["targets"].as_array())
            .flatten();
        Ok(targets
            .filter(|target| target["kind"][0] == "bin")
            .filter_map(|target| target["name"].as_str().map(str::to_owned))
            .collect())
    }

    /// Runs one of the build aliases of `.cargo/config.toml`.
    fn build(&self, alias: &str) -> Result<()> {
        eprintln!("cargo {alias} --release");
        let mut command = self.command();
        command
            .args([alias, "--release", "--target-dir"])
            .arg(&self.target);
        if self.assertions {
            command.args(ASSERTION_OPTIONS);
        }
        // The programs of the system keep the messages of their panics. The
        // others have no room for them.
        if self.assertions && alias == "build-switch" {
            command.args(["--config", "profile.release.panic='abort'"]);
        }
        let status = command.status().map_err(|error| self.no_cargo(&error))?;
        if !status.success() {
            return Err(Error::new(format!("cargo {alias} failed")));
        }
        Ok(())
    }

    /// The raw binary of a program that was just built, with `.bss` in it if
    /// `zeroed`.
    fn raw(&self, target: &str, name: &str, zeroed: bool) -> Result<Vec<u8>> {
        let path = self.target.join(target).join("release").join(name);
        Elf::parse(&read(&path)?)
            .and_then(|elf| elf.raw_binary(zeroed))
            .map_err(|error| Error::new(format!("{}: {error}", path.display())))
    }
}

fn create_directory(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)
        .map_err(|error| Error::new(format!("{}: {error}", path.display())))
}

/// The secure monitor: the parts that it carries, the monitor, and the program
/// that unpacks it.
fn build_exosphere(cargo: &mut Cargo<'_>, parts: &Path) -> Result<()> {
    cargo.build("build-exosphere-bpmp")?;
    cargo.build("build-exosphere")?;
    for (target, name) in [
        (dist::BOOT, "sc7fw"),
        (dist::BOOT, "rebootstub"),
        (dist::BARE, "exosphere_start"),
        (dist::BARE, "exosphere_warm_start"),
    ] {
        let file = name.strip_prefix("exosphere_").unwrap_or(name);
        write(
            &parts.join(format!("{file}.bin")),
            &cargo.raw(target, name, true)?,
        )?;
    }
    // The loader stub reads these as soon as the folder is given.
    for name in PACKED_PARTS {
        write(&parts.join(name), &[])?;
    }
    cargo.variables.push((EXOSPHERE_PARTS, parts.into()));
    cargo.build("build-exosphere")?;
    // The monitor clears its `.bss` itself, and the linker script gives it no
    // place behind the data that is loaded.
    let monitor = cargo.raw(dist::BARE, "exosphere", false)?;
    let (boot_code, program) = image::split_exosphere(&monitor)?;
    for (name, part) in PACKED_PARTS.into_iter().zip([boot_code, program]) {
        write(&parts.join(name), &part)?;
    }
    cargo.build("build-exosphere")
}

/// The boot loader: the memory training programs, the loader with them in it,
/// and the program that uncompresses the loader.
fn build_fusee(cargo: &mut Cargo<'_>, parts: &Path) -> Result<()> {
    cargo.build("build-fusee")?;
    for name in ["fusee_mtc_erista", "fusee_mtc_mariko"] {
        write(
            &parts.join(format!("{name}.bin")),
            &cargo.raw(dist::BOOT, name, true)?,
        )?;
    }
    cargo.variables.push((FUSEE_PARTS, parts.into()));
    cargo.build("build-fusee")?;
    let packed = parts.join("program.lz4");
    write(
        &packed,
        &image::fusee_lz4(&cargo.raw(dist::BOOT, "fusee", true)?)?,
    )?;
    cargo.variables.push((FUSEE_PROGRAM, packed.into()));
    cargo.build("build-fusee")?;
    let finished = cargo.raw(dist::BOOT, "fusee_loader_stub", true)?;
    if finished.len() > package3::FUSEE_LIMIT {
        return Err(Error::new(format!(
            "fusee.bin has {:#x} bytes, but the limit is {:#x}",
            finished.len(),
            package3::FUSEE_LIMIT
        )));
    }
    let path = parts.join("fusee.bin");
    write(&path, &finished)?;
    cargo.variables.push((AMS_FUSEE, path.into()));
    Ok(())
}

/// The commit as (16 digits of it, the name that upstream gives the version).
/// `ATMOSPHERE_GIT_HASH` and `ATMOSPHERE_GIT_REVISION` replace what git says.
fn revision(repository: &Path, given: Option<&str>) -> Result<(String, String)> {
    let git = |arguments: &[&str]| {
        let output = Command::new("git")
            .current_dir(repository)
            .args(arguments)
            .output()
            .ok()
            .filter(|output| output.status.success())?;
        String::from_utf8(output.stdout)
            .ok()
            .map(|text| text.trim().to_owned())
    };
    let set = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
    let hash = given
        .map(str::to_owned)
        .or_else(|| set(GIT_HASH))
        .or_else(|| git(&["rev-parse", "--short=16", "HEAD"]))
        .unwrap_or_else(|| "0".into());
    if u64::from_str_radix(&hash, 16).is_err() {
        return Err(Error::new(
            "the revision is not up to 16 hexadecimal digits",
        ));
    }
    let name = given
        .map(str::to_owned)
        .or_else(|| set(GIT_REVISION))
        .unwrap_or_else(|| {
            let branch = git(&["symbolic-ref", "--short", "HEAD"]).unwrap_or_default();
            let short = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "0".into());
            let dirty = match git(&["status", "--porcelain"]) {
                Some(changes) if !changes.is_empty() => "-dirty",
                _ => "",
            };
            format!("{branch}-{short}{dirty}")
        });
    // A branch can have folders in its name, which the names of files cannot.
    Ok((hash, name.replace('/', "-")))
}

/// Builds everything and writes the release into `out`.
pub fn build(options: &Options, out: &Path) -> Result<Release> {
    let (keys, tsec_keygen) = check_inputs(options)?;
    let (hash, revision_name) = revision(&options.repository, options.revision.as_deref())?;
    // `package3` has the first eight digits.
    let revision =
        u32::from_str_radix(hash.get(..8).unwrap_or(&hash), 16).expect("checked to be hexadecimal");
    let target = std::path::absolute(&options.target)
        .map_err(|error| Error::new(format!("{}: {error}", options.target.display())))?;
    let mut variables: Vec<(&str, OsString)> = vec![
        ("AMS_KEYS", keys.into()),
        (GIT_REVISION, (&revision_name).into()),
        (GIT_HASH, hash.into()),
    ];
    let inputs = Inputs {
        source: options.repository.clone(),
        target: target.clone(),
        profile: "release".to_owned(),
        tsec_keygen: Some(tsec_keygen),
        splash: options.splash.clone(),
        revision,
        revision_name,
        allow_missing: options.allow_missing,
        debug: options.debug,
    };
    // Before the build, which takes long.
    inputs.check_output(out)?;
    if options.assertions {
        variables.push(("CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS", "true".into()));
    }
    let mut cargo = Cargo {
        repository: &options.repository,
        target,
        assertions: options.assertions,
        variables,
    };
    let emummc = Cargo {
        repository: &options.repository.join(dist::EMUMMC),
        target: cargo.target.clone(),
        assertions: options.assertions,
        variables: cargo.variables.clone(),
    };
    let mut programs = cargo.programs()?;
    programs.append(&mut emummc.programs()?);
    let missing = inputs.missing_programs(|name| !programs.contains(name));
    if !missing.is_empty() {
        let list = missing.join(", ");
        if !options.allow_missing {
            return Err(Error::new(format!(
                "missing: {list}\nthe repository does not have these programs yet, \
                 --allow-missing makes an incomplete release without them"
            )));
        }
        eprintln!("missing: {list}");
    }

    let parts = cargo.target.join("ams-pack-parts");
    let exosphere = parts.join("exosphere");
    let fusee = parts.join("fusee");
    create_directory(&exosphere)?;
    create_directory(&fusee)?;
    build_exosphere(&mut cargo, &exosphere)?;
    build_fusee(&mut cargo, &fusee)?;
    if programs.contains("kernel") || programs.contains("kernel_ldr") {
        cargo.build("build-kernel")?;
    }
    cargo.build("build-switch")?;
    emummc.build("build-switch")?;
    dist::dist(&inputs, out)
}
