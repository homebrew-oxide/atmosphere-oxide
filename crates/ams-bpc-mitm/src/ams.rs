// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use ams_common::FatalErrorContext;
use ams_mitm_core::{Module, console, initialization, reboot};
use ams_os::expect_success;
use ams_os::thread::{ThreadStorage, system};
use ams_results::Result;
use ams_sf::{InBuffer, InStruct, MapAlias, Object, ServerManager, interface};
use ams_svc_user::manage_named_port;

const MAX_SESSIONS: usize = 4;

interface! {
    pub trait IAtmosphereInterface(0) => AtmosphereInterfaceClient {
        [65000] fn reboot_to_fatal_error(&self, context: InStruct<'_, FatalErrorContext, MapAlias>)
            -> Result;
        [65001] fn set_reboot_payload(&self, payload: InBuffer<'_>) -> Result;
    }
}

#[doc(alias = "AtmosphereService")]
struct Service;

static HAS_PAYLOAD: AtomicBool = AtomicBool::new(false);

impl IAtmosphereInterface for Service {
    fn reboot_to_fatal_error(&self, context: InStruct<'_, FatalErrorContext, MapAlias>) -> Result {
        reboot::reboot_to_fatal_error(console(), &context.read());
        Ok(())
    }

    fn set_reboot_payload(&self, payload: InBuffer<'_>) -> Result {
        let mut bytes = vec![0; payload.len()];
        payload.copy_to(&mut bytes);
        reboot::set_reboot_payload(console(), &bytes);
        if !HAS_PAYLOAD.swap(true, Relaxed) {
            initialization::start_initialize();
        }
        Ok(())
    }
}

static THREAD: ThreadStorage<0x8000> = ThreadStorage::new();

/// The port for the system modules of Atmosphère. It has to be there before anything can crash, so
/// it does not wait for the initialization.
pub static AMS_MODULE: Module = Module::new(&THREAD, system::BPC_IPC_SERVER, main);

fn main() {
    static SERVER: ServerManager<1, MAX_SESSIONS> = ServerManager::new();
    let port = expect_success(manage_named_port(c"bpc:ams", MAX_SESSIONS as i32));
    let port = port.expect("a new port has a handle");
    SERVER.register_object(
        port,
        Object::<dyn IAtmosphereInterface>::from_static(&Service),
    );
    SERVER.run();
}
