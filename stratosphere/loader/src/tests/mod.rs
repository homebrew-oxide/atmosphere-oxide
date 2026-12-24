// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod capabilities;
mod console;
mod creation;
mod files;
#[path = "../../../ro/src/tests/keys.rs"]
mod keys;
mod meta;
mod modules;
mod overrides;
mod session;

use ams_common::TargetFirmware;
use ams_fs_mock::MockFileSystem;
use ams_ldr::{CreateProcessFlags, IProcessManagerInterface, ProgramAttributes, ProgramInfo};
use ams_ncm_types::{ProgramId, ProgramLocation, StorageId};
use ams_os::set_target_firmware;
use ams_results::Result;
use ams_sf::CopyHandle;
use ams_sm::OverrideStatus;
use ams_svc_user::simulation::run;

use crate::Loader;
use console::{Console, Content, Process};
use files::{Compression, MODULI, NpdmFile, NsoFile};

pub const SYSTEM_ID: ProgramId = ProgramId(0x0100_0000_0000_1234);
pub const SYSTEM: ProgramLocation = ProgramLocation::new(SYSTEM_ID, StorageId::BUILT_IN_SYSTEM);

/// Runs a test with a version of the system.
fn with_firmware<R>(firmware: TargetFirmware, test: impl FnOnce() -> R) -> R {
    set_target_firmware(firmware);
    let result = test();
    set_target_firmware(TargetFirmware::CURRENT);
    result
}

/// Creates a loader. Without optimizations it needs more stack than a test has.
fn new_loader() -> Box<Loader<Console>> {
    let thread = std::thread::Builder::new().stack_size(0x100_0000);
    let thread = thread.spawn(|| Box::new(Loader::new(Console::new(), MODULI)));
    thread.unwrap().join().unwrap()
}

fn with_loader<R>(test: impl FnOnce(&Loader<Console>) -> R) -> R {
    run(|| {
        set_target_firmware(TargetFirmware::CURRENT);
        test(&new_loader())
    })
}

/// Runs a test on a version that does not need signatures.
fn with_old_loader<R>(test: impl FnOnce(&Loader<Console>) -> R) -> R {
    with_loader(|loader| with_firmware(TargetFirmware::V9_2_0, || test(loader)))
}

/// Returns the files of a program with one small module.
fn small_program(npdm: Vec<u8>) -> Content {
    let content = Content::default();
    let main = NsoFile::new(1, [0x1234, 0x800, 0x100], 0x2000, Compression::Lz4);
    content
        .files
        .add("/main.npdm", npdm)
        .add("/main", main.build());
    content
}

/// Installs a system module with one small module.
fn install_system(loader: &Loader<Console>) -> MockFileSystem {
    let content = small_program(NpdmFile::new(SYSTEM_ID).build());
    loader.system().install(SYSTEM, &content);
    content.files
}

fn program_info(
    loader: &Loader<Console>,
    location: ProgramLocation,
) -> Result<(ProgramInfo, OverrideStatus)> {
    loader.program_info(location, ProgramAttributes::default())
}

/// Creates a process the way the process manager does it.
fn start_with(
    loader: &Loader<Console>,
    location: ProgramLocation,
    flags: CreateProcessFlags,
) -> Result<Process> {
    let (_, status) = program_info(loader, location)?;
    let pin = loader.pin_program_with_override(location, status)?;
    let attributes = ProgramAttributes::default();
    let process = loader.create_process(pin, flags, CopyHandle(None), attributes);
    loader.unpin_program(pin)?;
    let process = process?.0.expect("the process has a handle");
    let id = ams_svc_user::process_id(process.raw())?;
    Ok(loader.system().process(id))
}

fn start(loader: &Loader<Console>, location: ProgramLocation) -> Result<Process> {
    start_with(loader, location, CreateProcessFlags::empty())
}
