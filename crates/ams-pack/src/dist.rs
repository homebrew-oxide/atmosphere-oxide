// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Lays out the release folder like `make dist-no-debug`.

use std::path::{Path, PathBuf};

use crate::package3::{self, Parts, Versions};
use crate::{
    Descriptor, Error, Result, elf::Elf, image, kip, npdm, nro, nso, pfs0, read, romfs, write,
};

const HORIZON: &str = "aarch64-nintendo-switch-freestanding";
const BARE: &str = "aarch64-unknown-none-softfloat";
const BOOT: &str = "thumbv4t-none-eabi";

/// Where cargo puts every program, as (name, target, file).
pub const PROGRAMS: [(&str, &str, &str); 34] = [
    ("fusee", BOOT, "fusee"),
    ("fusee_loader_stub", BOOT, "fusee_loader_stub"),
    ("exosphere_loader_stub", BARE, "exosphere_loader_stub"),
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
    ("eclct.stub", HORIZON, "eclct_stub"),
    ("fatal", HORIZON, "fatal"),
    ("creport", HORIZON, "creport"),
    ("ro", HORIZON, "ro"),
    ("pgl", HORIZON, "pgl"),
    ("LogManager", HORIZON, "LogManager"),
    ("memlet", HORIZON, "memlet"),
    ("htc", HORIZON, "htc"),
    ("dmnt.gen2", HORIZON, "dmnt_gen2"),
    ("TioServer", HORIZON, "TioServer"),
    ("reboot_to_payload", HORIZON, "reboot_to_payload"),
    ("daybreak", HORIZON, "daybreak"),
    ("haze", HORIZON, "haze"),
    // Built by upstream but not part of the release.
    ("jpegdec", HORIZON, "jpegdec"),
];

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

/// The applications in `switch`, with their names in the menu.
const APPLICATIONS: [(&str, &str); 3] = [
    ("reboot_to_payload", "Reboot to Payload"),
    ("daybreak", "Daybreak"),
    ("haze", "USB File Transfer"),
];

/// The files behind the program of daybreak, and the folder that they are in. The build of the
/// program writes the RomFS.
const DAYBREAK: &str = "troposphere/daybreak";
const DAYBREAK_ICON: &str = "icon.jpg";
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
            self.source.join("emummc/program")
        } else {
            self.source.join("stratosphere").join(name)
        };
        folder.join(format!("{name}.json"))
    }

    fn daybreak_icon(&self) -> PathBuf {
        self.source.join(DAYBREAK).join(DAYBREAK_ICON)
    }

    fn daybreak_romfs(&self, name: &str) -> PathBuf {
        self.source.join(DAYBREAK).join("romfs").join(name)
    }

    /// Every file that the release needs and that is not there.
    pub fn missing(&self) -> Vec<String> {
        let programs = PROGRAMS.iter().filter(|program| program.0 != "jpegdec");
        let descriptions = std::iter::once("emummc")
            .chain(KIPS)
            .chain(MODULES.iter().map(|module| module.0));
        let mut missing: Vec<String> = programs
            .map(|program| self.program(program.0))
            .chain(descriptions.map(|name| self.description(name)))
            .chain([self.daybreak_icon()])
            .chain(DAYBREAK_ROMFS.map(|name| self.daybreak_romfs(name)))
            .chain(self.tsec_keygen.clone())
            .chain(self.splash.clone())
            .filter(|path| !path.is_file())
            .map(|path| path.display().to_string())
            .collect();
        if self.tsec_keygen.is_none() {
            missing.push("tsec_keygen.bin (give it with --tsec-keygen)".to_owned());
        }
        missing
    }

    fn descriptor(&self, name: &str) -> Result<Descriptor> {
        let path = self.description(name);
        Descriptor::parse(&read(&path)?).map_err(|error| in_file(&path, &error))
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

/// Writes the release folder and `fusee.bin` into `out`, and returns the folder.
/// The folder must not exist yet.
pub fn dist(inputs: &Inputs, out: &Path) -> Result<PathBuf> {
    let missing = inputs.missing();
    if !missing.is_empty() {
        return Err(Error::new(format!(
            "{} files are missing:\n  {}",
            missing.len(),
            missing.join("\n  ")
        )));
    }
    let versions = Versions::new(inputs.revision);
    let release = out.join(format!(
        "atmosphere-{}-{:08x}",
        versions.release, inputs.revision
    ));
    if release.exists() {
        return Err(Error::new(format!(
            "{} is already there",
            release.display()
        )));
    }

    // Everything is built before the first file is written.
    let package3 = build_package3(inputs, &versions)?;
    let fusee = inputs.binary("fusee_loader_stub", true)?;
    let mut stratosphere = romfs::Tree::default();
    for (name, id) in MODULES {
        let main = inputs.convert(name, |elf| nso::from_elf(elf, None))?;
        let meta = npdm::from_descriptor(&inputs.descriptor(name)?)?;
        let nsp = pfs0::build(&[("main", &main), ("main.npdm", &meta)])?;
        stratosphere.add_file(&format!("atmosphere/contents/{id:016x}/exefs.nsp"), nsp);
    }
    let stratosphere = stratosphere.build()?;
    let daybreak_icon = read(&inputs.daybreak_icon())?;
    let mut daybreak_romfs = romfs::Tree::default();
    for name in DAYBREAK_ROMFS {
        daybreak_romfs.add_file(name, read(&inputs.daybreak_romfs(name))?);
    }
    let daybreak_romfs = daybreak_romfs.build()?;
    let mut applications = Vec::new();
    for (name, title) in APPLICATIONS {
        let control = nro::Control {
            title,
            author: "Atmosphere-NX",
            version: "1.0.0",
        };
        let mut assets = nro::Assets {
            control: Some(control),
            ..nro::Assets::default()
        };
        if name == "daybreak" {
            assets.icon = &daybreak_icon;
            assets.romfs = &daybreak_romfs;
        }
        let application = inputs.convert(name, |elf| nro::from_elf(elf, &assets))?;
        applications.push((name, application));
    }

    let atmosphere = release.join("atmosphere");
    for folder in [
        "fatal_errors",
        "config_templates",
        "config",
        "flags",
        "kip_patches",
        "hbl_html/accessible-urls",
    ] {
        create_directory(&atmosphere.join(folder))?;
    }
    create_directory(&release.join("switch"))?;
    write(&atmosphere.join("reboot_payload.bin"), &fusee)?;
    write(&atmosphere.join("package3"), &package3)?;
    write(&atmosphere.join("stratosphere.romfs"), &stratosphere)?;
    for (name, text) in TEMPLATES {
        write(
            &atmosphere.join("config_templates").join(name),
            text.as_bytes(),
        )?;
    }
    write(
        &atmosphere.join("hbl_html/accessible-urls/accessible-urls.txt"),
        ACCESSIBLE_URLS.as_bytes(),
    )?;
    for (name, data) in applications {
        write(&release.join(format!("switch/{name}.nro")), &data)?;
    }
    write(&out.join("fusee.bin"), &fusee)?;
    Ok(release)
}

fn build_package3(inputs: &Inputs, versions: &Versions) -> Result<Vec<u8>> {
    let pack = |name| {
        let descriptor = inputs.descriptor(name)?;
        inputs.convert(name, |elf| kip::from_elf(elf, &descriptor))
    };
    let mut kips = Vec::new();
    for name in KIPS {
        kips.push(pack(name)?);
    }
    let tsec_keygen = inputs.tsec_keygen.as_deref().map(read).transpose()?;
    let splash = inputs.splash.as_deref().map(read).transpose()?;
    let mesosphere = image::mesosphere(
        &inputs.binary("kernel_ldr", false)?,
        &inputs.binary("kernel", false)?,
        &[],
    )?;
    package3::build(
        &Parts {
            warmboot: &inputs.binary("warmboot", true)?,
            tsec_keygen: &tsec_keygen.unwrap_or_default(),
            mariko_fatal: &inputs.binary("mariko_fatal", true)?,
            fusee_program: &inputs.binary("fusee", true)?,
            exosphere: &image::exosphere(&inputs.binary("exosphere_loader_stub", true)?),
            mesosphere: &mesosphere,
            emummc: &kip::unpack(&pack("emummc")?)?,
            kips: std::array::from_fn(|index| kips[index].as_slice()),
            splash: splash.as_deref(),
            fusee: &inputs.binary("fusee_loader_stub", true)?,
            reboot_stub: &inputs.binary("rebootstub", true)?,
        },
        versions,
    )
}
