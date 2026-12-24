// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Lets the web applets open pages of homebrew and pages on the SD card.
//!
//! An applet asks `ns` whether a program has pages before it opens them. [`MODULE`] says yes for the
//! homebrew loader and for programs with a folder `manual_html` on the SD card. The files themselves
//! come from the server in front of `fsp-srv`. The service is `ns:web`, or `ns:am` before 3.0.0.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod application_manager;
mod web;

pub use application_manager::{AmMitmInterfaceClient, IAmMitmInterface};
pub use web::{
    DocumentInterfaceClient, IDocumentInterface, IWebMitmInterface, WebMitmInterfaceClient,
};

use ams_mitm_core::{Module, install_mitm, sd_card, wait_initialized};
use ams_ncm_types::{ContentType, ProgramId};
use ams_os::thread::ThreadStorage;
use ams_os::thread::system::{self, SystemThread};
use ams_os::{expect_success, target_firmware};
use ams_pm::Information;
use ams_sf::{ForwardSession, ObjectPool, Result, ServerManager, TargetFirmware};
use ams_sm::{MitmProcessInfo, ServiceManager};

const MAX_SESSIONS: usize = 5;

static FORWARDS: ObjectPool<ForwardSession, MAX_SESSIONS> = ObjectPool::new();
static THREAD: ThreadStorage<0x8000> = ThreadStorage::new();

/// The server in front of `ns:web` or `ns:am`.
pub static MODULE: Module = Module::new(
    &THREAD,
    SystemThread {
        name: "ams.mitm_ns.IpcServer",
        priority: system::NS_APPLICATION_MANAGER_IPC_SESSION.priority - 1,
    },
    main,
);

fn main() {
    static SERVER: ServerManager<1, MAX_SESSIONS> = ServerManager::new();
    wait_initialized();
    let (name, accept) = match target_firmware() < TargetFirmware::V3_0_0 {
        true => (application_manager::NAME, application_manager::accept as _),
        false => (web::NAME, web::accept as _),
    };
    let port = expect_success(install_mitm(name, should_mitm));
    SERVER.register_mitm(port, accept);
    SERVER.run();
}

#[doc(alias = "ShouldMitm")]
fn should_mitm(client: &MitmProcessInfo) -> bool {
    ProgramId(client.program_id).is_web_applet()
}

fn is_hbl(program_id: ProgramId) -> Result<bool> {
    Information::open(&ServiceManager::open()?)?.is_hbl_program_id(program_id)
}

/// Returns whether the applet can open the pages even if the program has none itself.
fn has_other_pages(program_id: ProgramId, content_type: ContentType) -> bool {
    is_hbl(program_id) == Ok(true)
        || content_type == ContentType::HTML_DOCUMENT && sd_card::has_manual_html(program_id)
}
