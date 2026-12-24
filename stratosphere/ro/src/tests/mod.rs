// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

pub mod console;
mod keys;
mod loading;
mod session;

use std::sync::atomic::Ordering::Relaxed;

use ams_ro::NrrHeader;
use ams_svc_user::simulation::{OtherProcess, add_process, process_handle, run};

use crate::RelocatableObjects;
use console::{Console, HEAP, MODULI, PROGRAM};

type Modules = RelocatableObjects<Console>;

/// The process that loads modules.
const PROCESS: u64 = 0x99;

/// Where tests put lists, modules and variables.
const LIST: u64 = HEAP + 0x1_0000;
const FILE: u64 = HEAP + 0x4_0000;
const VARIABLES: u64 = HEAP + 0x8_0000;

/// Runs a test on a console that needs no signatures.
fn with_eased<R>(test: impl FnOnce(&Modules) -> R) -> R {
    with_modules(|modules| {
        modules.system().is_eased.store(true, Relaxed);
        test(modules)
    })
}

fn with_modules<R>(test: impl FnOnce(&Modules) -> R) -> R {
    run(|| {
        add_process(OtherProcess::new(PROCESS, PROGRAM, "loads"));
        let modules = Modules::new(Console::new(), MODULI);
        modules
            .register_process(process_handle(PROCESS), PROCESS)
            .unwrap();
        test(&modules)
    })
}

/// Registers a list that is not necessarily good.
fn register(modules: &Modules, list: &[u8]) -> ams_results::Result {
    modules.system().write(LIST, list);
    let kind = Some(ams_ro::NrrKind::USER);
    modules.register_list(PROCESS, None, LIST, list.len() as u64, kind)
}
