// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Lays out the release folder and its archive like `make dist-no-debug`, and
//! the archive of the ELF files like `make dist`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::descriptor::{field, number};
use crate::package3::{self, Parts, Versions};
use crate::{
    Descriptor, Error, Result, elf::Elf, image, kip, npdm, nro, nso, pfs0, read, romfs, write, zip,
};

const HORIZON: &str = "aarch64-nintendo-switch-freestanding";
pub(crate) const BARE: &str = "aarch64-unknown-none-softfloat";
pub(crate) const BOOT: &str = "thumbv4t-none-eabi";

/// Where cargo puts every program, as (upstream name, target, name of the binary).
pub const PROGRAMS: [(&str, &str, &str); 36] = [
    ("fusee", BOOT, "fusee"),
    ("fusee_loader_stub", BOOT, "fusee_loader_stub"),
    ("exosphere_loader_stub", BARE, "exosphere_loader_stub"),
    ("exosphere", BARE, "exosphere"),
    ("sc7fw", BOOT, "sc7fw"),
    ("warmboot", BOOT, "warmboot"),
    ("mariko_fatal", BARE, "mariko_fatal"),
    ("rebootstub", BOOT, "rebootstub"),
    ("kernel_ldr", BARE, "kernel_ldr"),
    ("kernel", BARE, "kernel"),
    ("emummc", HORIZON, "emummc"),
    ("loader", HORIZON, "loader"),
    ("ncm", HORIZON, "ncm"),
    ("pm", HORIZON, "pm"),
    ("sm", HORIZON, "sm"),
    ("boot", HORIZON, "boot"),
    ("spl", HORIZON, "spl"),
    ("ams_mitm", HORIZON, "ams_mitm"),
    ("boot2", HORIZON, "boot2"),
    ("dmnt", HORIZON, "dmnt"),
    ("cs", HORIZON, "cs"),
    ("erpt", HORIZON, "erpt"),
    ("eclct.stub", HORIZON, "eclct-stub"),
    ("fatal", HORIZON, "fatal"),
    ("creport", HORIZON, "creport"),
    ("ro", HORIZON, "ro"),
    ("pgl", HORIZON, "pgl"),
    ("LogManager", HORIZON, "LogManager"),
    ("memlet", HORIZON, "memlet"),
    ("htc", HORIZON, "htc"),
    ("dmnt.gen2", HORIZON, "dmnt-gen2"),
    ("TioServer", HORIZON, "TioServer"),
    ("reboot_to_payload", HORIZON, "reboot_to_payload"),
    ("daybreak", HORIZON, "daybreak"),
    ("haze", HORIZON, "haze"),
    // Only in the archive of the ELF files.
    ("jpegdec", HORIZON, "jpegdec"),
];

/// The repository with the program that redirects the internal storage, next to
/// this one.
pub(crate) const EMUMMC: &str = "../emummc-oxide";

/// The initial processes, in the order of [`package3::KIP_NAMES`].
const KIPS: [&str; 7] = ["loader", "ncm", "pm", "sm", "boot", "spl", "ams_mitm"];

/// The system modules of `stratosphere.romfs`, with their program identifiers.
const MODULES: [(&str, u64); 14] = [
    ("boot2", 0x0100_0000_0000_0008),
    ("dmnt", 0x0100_0000_0000_000D),
    ("cs", 0x0100_0000_0000_0017),
    ("erpt", 0x0100_0000_0000_002B),
    ("eclct.stub", 0x0100_0000_0000_0032),
    ("fatal", 0x0100_0000_0000_0034),
    ("creport", 0x0100_0000_0000_0036),
    ("ro", 0x0100_0000_0000_0037),
    ("pgl", 0x0100_0000_0000_0042),
    ("LogManager", 0x0100_0000_0000_0420),
    ("htc", 0x0100_0000_0000_B240),
    ("dmnt.gen2", 0x0100_0000_0000_D609),
    ("TioServer", 0x0100_0000_0000_D623),
    ("memlet", 0x0100_0000_0000_0421),
];

/// The applications in `switch`, with their names in the menu and their icons.
const APPLICATIONS: [(&str, &str, &str); 3] = [
    (
        "reboot_to_payload",
        "Reboot to Payload",
        "troposphere/reboot_to_payload/reboot_to_payload.jpg",
    ),
    ("daybreak", "Daybreak", "troposphere/daybreak/icon.jpg"),
    ("haze", "USB File Transfer", "troposphere/haze/icon.jpg"),
];

/// The folder of daybreak and the files of its RomFS, which the build of the
/// program writes.
const DAYBREAK: &str = "troposphere/daybreak";
const DAYBREAK_ROMFS: [&str; 2] = ["shaders/fill_aa_fsh.dksh", "shaders/fill_vsh.dksh"];

const TEMPLATES: [(&str, &str); 4] = [
    (
        "stratosphere.ini",
        include_str!("../../../config_templates/stratosphere.ini"),
    ),
    (
        "override_config.ini",
        include_str!("../../../config_templates/override_config.ini"),
    ),
    (
        "system_settings.ini",
        include_str!("../../../config_templates/system_settings.ini"),
    ),
    (
        "exosphere.ini",
        include_str!("../../../config_templates/exosphere.ini"),
    ),
];

const ACCESSIBLE_URLS: &str =
    include_str!("../../../config_templates/hbl_html/accessible-urls/accessible-urls.txt");

/// The names of the ELF files that do not have the name of their program.
const ELF_NAMES: [(&str, &str); 8] = [
    ("fusee_loader_stub", "fusee-loader-stub"),
    ("fusee", "fusee-program"),
    ("exosphere_loader_stub", "exosphere-loader-stub"),
    ("exosphere", "exosphere-program"),
    ("warmboot", "exosphere-warmboot"),
    ("mariko_fatal", "exosphere-mariko-fatal"),
    ("sc7fw", "exosphere-sc7fw"),
    ("rebootstub", "exosphere-rebootstub"),
];

/// The folders that the archive has even though nothing is in them.
const FOLDERS: [&str; 6] = [
    "atmosphere/config/",
    "atmosphere/fatal_errors/",
    "atmosphere/flags/",
    "atmosphere/kip_patches/",
    "atmosphere/hbl_html/accessible-urls/",
    "switch/",
];

/// What a release is made from.
#[derive(Debug)]
pub struct Inputs {
    /// The root of this repository, for the descriptions of the programs.
    pub source: PathBuf,
    pub target: PathBuf,
    pub profile: String,
    pub tsec_keygen: Option<PathBuf>,
    pub splash: Option<PathBuf>,
    pub revision: u32,
    /// The commit as the names of the folder and the archives have it.
    pub revision_name: String,
    /// Leaves out the programs that are not there, and marks the release as
    /// incomplete.
    pub allow_missing: bool,
    /// Also writes the archive with the ELF files.
    pub debug: bool,
}

/// What [`dist`] wrote.
#[derive(Debug)]
pub struct Release {
    pub folder: PathBuf,
    pub archive: PathBuf,
    pub debug_archive: Option<PathBuf>,
    /// The programs that are left out.
    pub missing: Vec<&'static str>,
    /// The parts with a limit, as (name, size, limit).
    pub sizes: Vec<(&'static str, usize, usize)>,
}

impl Inputs {
    fn program(&self, name: &str) -> PathBuf {
        let (_, target, file) = PROGRAMS
            .iter()
            .find(|program| program.0 == name)
            .expect("the program is in the table");
        self.target.join(target).join(&self.profile).join(file)
    }

    fn description(&self, name: &str) -> PathBuf {
        let folder = if name == "emummc" {
            self.source.join(EMUMMC).join("program")
        } else {
            self.source.join("stratosphere").join(name)
        };
        folder.join(format!("{name}.json"))
    }

    fn daybreak_romfs(&self, name: &str) -> PathBuf {
        self.source.join(DAYBREAK).join("romfs").join(name)
    }

    /// The programs that the release needs and that `is_missing`.
    pub fn missing_programs(&self, is_missing: impl Fn(&'static str) -> bool) -> Vec<&'static str> {
        PROGRAMS
            .iter()
            .filter(|program| self.debug || program.0 != "jpegdec")
            .filter(|program| is_missing(program.2))
            .map(|program| program.0)
            .collect()
    }

    fn is_built(&self, name: &str) -> bool {
        self.program(name).is_file()
    }

    /// Fails if something that is needed is not there, and returns the programs
    /// that are left out.
    fn check_files(&self) -> Result<Vec<&'static str>> {
        let missing = self.missing_programs(|file| {
            let program = PROGRAMS.iter().find(|program| program.2 == file);
            !self.is_built(program.expect("from the table").0)
        });
        let descriptions = std::iter::once("emummc")
            .chain(KIPS)
            .chain(MODULES.iter().map(|module| module.0))
            .filter(|name| self.is_built(name))
            .map(|name| self.description(name));
        let icons = APPLICATIONS
            .iter()
            .filter(|application| !self.allow_missing || self.is_built(application.0))
            .map(|application| self.source.join(application.2));
        let shaders = DAYBREAK_ROMFS
            .iter()
            .filter(|_| !self.allow_missing || self.is_built("daybreak"))
            .map(|name| self.daybreak_romfs(name));
        let mut files: Vec<String> = descriptions
            .chain(icons)
            .chain(shaders)
            .chain(self.tsec_keygen.clone())
            .chain(self.splash.clone())
            .filter(|path| !path.is_file())
            .map(|path| path.display().to_string())
            .collect();
        if self.tsec_keygen.is_none() {
            files.push("tsec_keygen.bin (give it with --tsec-keygen)".to_owned());
        }
        if !self.allow_missing {
            files.extend(
                missing
                    .iter()
                    .map(|name| format!("the program {name} ({})", self.program(name).display())),
            );
        }
        if files.is_empty() {
            Ok(missing)
        } else {
            Err(Error::new(format!(
                "{} files are missing:\n  {}",
                files.len(),
                files.join("\n  ")
            )))
        }
    }

    fn names(&self, out: &Path, incomplete: bool) -> (PathBuf, PathBuf, PathBuf) {
        let mark = if incomplete { "-incomplete" } else { "" };
        let name = format!(
            "atmosphere-{}-{}{mark}",
            ams_common::RELEASE_VERSION,
            self.revision_name
        );
        (
            out.join(&name),
            out.join(format!("{name}.zip")),
            out.join(format!("{name}-debug.zip")),
        )
    }

    /// Fails if `out` already has this release, which is never written over.
    pub fn check_output(&self, out: &Path) -> Result<()> {
        for incomplete in [false, true] {
            let (folder, archive, debug_archive) = self.names(out, incomplete);
            for path in [folder, archive, debug_archive] {
                if path.exists() {
                    return Err(Error::new(format!("{} is already there", path.display())));
                }
            }
        }
        Ok(())
    }

    fn descriptor(&self, name: &str) -> Result<Descriptor> {
        let path = self.description(name);
        let descriptor =
            Descriptor::parse(&read(&path)?).map_err(|error| in_file(&path, &error))?;
        // The kernel maps stacks in pages, which the tools do not check.
        let stack_size = field(&descriptor.0, "main_thread_stack_size")
            .and_then(number)
            .map_err(|error| in_file(&path, &error))?;
        if stack_size % 0x1000 != 0 {
            let message = "main_thread_stack_size is not a multiple of a page";
            return Err(in_file(&path, &Error::new(message)));
        }
        Ok(descriptor)
    }

    fn convert<T>(&self, name: &str, convert: impl FnOnce(&[u8]) -> Result<T>) -> Result<T> {
        let path = self.program(name);
        convert(&read(&path)?).map_err(|error| in_file(&path, &error))
    }

    fn binary(&self, name: &str, zeroed: bool) -> Result<Vec<u8>> {
        self.convert(name, |elf| Elf::parse(elf)?.raw_binary(zeroed))
    }
}

fn in_file(path: &Path, error: &Error) -> Error {
    Error::new(format!("{}: {error}", path.display()))
}

fn create_directory(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)
        .map_err(|error| Error::new(format!("{}: {error}", path.display())))
}

/// The content of the release, by path. Paths of folders end with `/` and have
/// no content.
#[derive(Default)]
struct Files(BTreeMap<String, Vec<u8>>);

impl Files {
    fn add_folder(&mut self, path: &str) {
        for (end, _) in path.match_indices('/') {
            self.0.insert(path[..=end].to_owned(), Vec::new());
        }
    }

    fn add(&mut self, path: &str, data: Vec<u8>) {
        if let Some((folder, _)) = path.rsplit_once('/') {
            self.add_folder(&format!("{folder}/"));
        }
        self.0.insert(path.to_owned(), data);
    }

    fn write(&self, folder: &Path) -> Result<()> {
        create_directory(folder)?;
        for (path, data) in &self.0 {
            if path.ends_with('/') {
                create_directory(&folder.join(path))?;
            } else {
                write(&folder.join(path), data)?;
            }
        }
        Ok(())
    }

    fn archive(self, level: u8) -> Result<Vec<u8>> {
        zip::build(&self.0.into_iter().collect::<Vec<_>>(), level)
    }
}

/// Writes the release folder, its archive and `fusee.bin` into `out`.
pub fn dist(inputs: &Inputs, out: &Path) -> Result<Release> {
    let missing = inputs.check_files()?;
    inputs.check_output(out)?;
    let (folder, archive, debug_archive) = inputs.names(out, !missing.is_empty());

    // Everything is built before the first file is written.
    let versions = Versions::new(inputs.revision);
    let (package3, sizes) = build_package3(inputs, &versions)?;
    let fusee = inputs.binary("fusee_loader_stub", true)?;
    let mut stratosphere = romfs::Tree::default();
    for (name, id) in MODULES {
        if !inputs.is_built(name) {
            continue;
        }
        let main = inputs.convert(name, |elf| nso::from_elf(elf, None))?;
        let meta = npdm::from_descriptor(&inputs.descriptor(name)?)?;
        let nsp = pfs0::build(&[("main", &main), ("main.npdm", &meta)])?;
        stratosphere.add_file(&format!("atmosphere/contents/{id:016x}/exefs.nsp"), nsp);
    }

    let mut daybreak_romfs = romfs::Tree::default();
    if inputs.is_built("daybreak") {
        for name in DAYBREAK_ROMFS {
            daybreak_romfs.add_file(name, read(&inputs.daybreak_romfs(name))?);
        }
    }
    let daybreak_romfs = daybreak_romfs.build()?;

    let mut files = Files::default();
    for path in FOLDERS {
        files.add_folder(path);
    }
    if !fusee.is_empty() {
        files.add("atmosphere/reboot_payload.bin", fusee.clone());
    }
    files.add("atmosphere/package3", package3);
    files.add("atmosphere/stratosphere.romfs", stratosphere.build()?);
    for (name, text) in TEMPLATES {
        files.add(&format!("atmosphere/config_templates/{name}"), text.into());
    }
    files.add(
        "atmosphere/hbl_html/accessible-urls/accessible-urls.txt",
        ACCESSIBLE_URLS.into(),
    );
    for (name, title, icon) in APPLICATIONS {
        if !inputs.is_built(name) {
            continue;
        }
        let control = nro::Control {
            title,
            author: "Atmosphere-NX",
            version: "1.0.0",
        };
        let icon = read(&inputs.source.join(icon))?;
        let mut assets = nro::Assets {
            icon: &icon,
            control: Some(control),
            romfs: &[],
        };
        if name == "daybreak" {
            assets.romfs = &daybreak_romfs;
        }
        let application = inputs.convert(name, |elf| nro::from_elf(elf, &assets))?;
        files.add(&format!("switch/{name}.nro"), application);
    }
    if !missing.is_empty() {
        let text = format!(
            "This release is incomplete and must not be used on a console.\nmissing: {}\n",
            missing.join(", ")
        );
        files.add("INCOMPLETE.txt", text.into_bytes());
    }

    let debug_files = inputs.debug.then(|| debug_files(inputs)).transpose()?;

    files.write(&folder)?;
    write(&archive, &files.archive(6)?)?;
    if !fusee.is_empty() {
        write(&out.join("fusee.bin"), &fusee)?;
    }
    let debug_archive = match debug_files {
        Some(files) => {
            write(&debug_archive, &files.archive(1)?)?;
            Some(debug_archive)
        }
        None => None,
    };
    Ok(Release {
        folder,
        archive,
        debug_archive,
        missing,
        sizes,
    })
}

fn debug_files(inputs: &Inputs) -> Result<Files> {
    let mut files = Files::default();
    for (name, _, _) in PROGRAMS {
        // Upstream's archive does not have the program of emuMMC.
        if name == "emummc" || !inputs.is_built(name) {
            continue;
        }
        let elf_name = ELF_NAMES
            .iter()
            .find(|entry| entry.0 == name)
            .map_or(name, |entry| entry.1);
        files.add(&format!("{elf_name}.elf"), read(&inputs.program(name))?);
    }
    Ok(files)
}

type Sizes = Vec<(&'static str, usize, usize)>;

fn build_package3(inputs: &Inputs, versions: &Versions) -> Result<(Vec<u8>, Sizes)> {
    let pack = |name| {
        if !inputs.is_built(name) {
            return Ok(Vec::new());
        }
        let descriptor = inputs.descriptor(name)?;
        inputs.convert(name, |elf| kip::from_elf(elf, &descriptor))
    };
    let binary = |name, zeroed| {
        if inputs.is_built(name) {
            inputs.binary(name, zeroed)
        } else {
            Ok(Vec::new())
        }
    };
    let mut kips = Vec::new();
    for name in KIPS {
        kips.push(pack(name)?);
    }
    let emummc = pack("emummc")?;
    let emummc = if emummc.is_empty() {
        emummc
    } else {
        kip::unpack(&emummc)?
    };
    let tsec_keygen = inputs.tsec_keygen.as_deref().map(read).transpose()?;
    let tsec_keygen = tsec_keygen.unwrap_or_default();
    let splash = inputs.splash.as_deref().map(read).transpose()?;
    let kernel_loader = binary("kernel_ldr", false)?;
    let kernel = binary("kernel", false)?;
    let mesosphere = if kernel_loader.is_empty() || kernel.is_empty() {
        Vec::new()
    } else {
        image::mesosphere(&kernel_loader, &kernel, &[])?
    };
    let mut fusee_program = binary("fusee", true)?;
    if fusee_program.is_empty() {
        fusee_program = vec![0; image::FUSEE_PROGRAM_SIZE];
    }
    let loader_stub = binary("exosphere_loader_stub", true)?;
    let exosphere = if loader_stub.is_empty() {
        loader_stub
    } else {
        image::exosphere(&loader_stub)
    };
    let fusee = binary("fusee_loader_stub", true)?;
    let parts = Parts {
        warmboot: &binary("warmboot", true)?,
        tsec_keygen: &tsec_keygen,
        mariko_fatal: &binary("mariko_fatal", true)?,
        fusee_program: &fusee_program,
        exosphere: &exosphere,
        mesosphere: &mesosphere,
        emummc: &emummc,
        kips: std::array::from_fn(|index| kips[index].as_slice()),
        splash: splash.as_deref(),
        fusee: &fusee,
        reboot_stub: &binary("rebootstub", true)?,
    };
    let package3 = package3::build(&parts, versions)?;
    let processes: usize = std::iter::once(parts.emummc)
        .chain(parts.kips)
        .map(|kip| kip.len().next_multiple_of(0x10))
        .sum();
    let sizes = vec![
        ("fusee.bin", parts.fusee.len(), package3::FUSEE_LIMIT),
        (
            "exosphere.bin",
            parts.exosphere.len(),
            package3::EXOSPHERE_LIMIT,
        ),
        (
            "warmboot.bin",
            parts.warmboot.len(),
            package3::WARMBOOT_LIMIT,
        ),
        (
            "mariko_fatal.bin",
            parts.mariko_fatal.len(),
            package3::MARIKO_FATAL_LIMIT,
        ),
        (
            "rebootstub.bin",
            parts.reboot_stub.len(),
            package3::REBOOT_STUB_LIMIT,
        ),
        (
            "mesosphere.bin",
            parts.mesosphere.len(),
            package3::MESOSPHERE_LIMIT,
        ),
        ("initial processes", processes, package3::KIPS_LIMIT),
    ];
    Ok((package3, sizes))
}
