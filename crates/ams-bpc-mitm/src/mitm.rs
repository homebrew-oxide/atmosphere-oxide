// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_mitm_core::{Module, console, install_mitm, reboot, wait_initialized};
use ams_ncm_types::SystemProgramId;
use ams_os::thread::{ThreadStorage, system};
use ams_os::{expect_success, target_firmware};
use ams_results::sm::mitm::SHOULD_FORWARD_TO_SESSION;
use ams_sf::{
    AnyObject, Cmif, ForwardSession, Object, ObjectPool, Result, ServerManager, mitm_interface,
};
use ams_sm::{MitmProcessInfo, ServiceName};

const MAX_SESSIONS: usize = 13;

fn service_name() -> ServiceName {
    match target_firmware() >= ams_common::TargetFirmware::V2_0_0 {
        true => ServiceName::new("bpc"),
        false => ServiceName::new("bpc:c"),
    }
}

mitm_interface! {
    pub trait IBpcMitmInterface(0xF6C2_77FD) => BpcMitmInterfaceClient {
        [0] fn shutdown_system(&self) -> Result;
        [1] fn reboot_system(&self) -> Result;
    }
}

#[doc(alias = "BpcMitmService")]
struct Service;

impl IBpcMitmInterface for Service {
    fn shutdown_system(&self) -> Result {
        reboot::shutdown_system(console());
        Ok(())
    }

    fn reboot_system(&self) -> Result {
        if !reboot::is_reboot_managed() {
            return Err(SHOULD_FORWARD_TO_SESSION);
        }
        reboot::reboot_system(console());
        Ok(())
    }
}

/// Programs that let the user restart the console: the power menu, which is in another program since
/// 14.0.0, the screen for fatal errors, and homebrew.
#[doc(alias = "ShouldMitm")]
fn should_mitm(client: &MitmProcessInfo) -> bool {
    [
        SystemProgramId::AM,
        SystemProgramId::OMM,
        SystemProgramId::FATAL,
    ]
    .iter()
    .any(|id| id.0 == client.program_id)
        || client.override_status.is_hbl()
}

static FORWARDS: ObjectPool<ForwardSession, MAX_SESSIONS> = ObjectPool::new();

#[doc(alias = "OnNeedsToAccept")]
fn accept() -> Result<(AnyObject<Cmif>, Object<ForwardSession>)> {
    let (_, forward) = ams_mitm::acknowledge(service_name(), &FORWARDS)?;
    Ok((
        Object::<dyn IBpcMitmInterface>::from_static(&Service).into(),
        forward,
    ))
}

static THREAD: ThreadStorage<0x8000> = ThreadStorage::new();

/// The server in front of `bpc`.
pub static MODULE: Module = Module::new(&THREAD, system::BPC_IPC_SERVER, main);

fn main() {
    static SERVER: ServerManager<1, MAX_SESSIONS> = ServerManager::new();
    wait_initialized();
    let port = expect_success(install_mitm(service_name(), should_mitm));
    SERVER.register_mitm(port, accept);
    SERVER.run();
}
