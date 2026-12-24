// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_mitm::{Query, QueryServer};
use ams_os::thread::{ThreadStorage, system};
use ams_os::{Mutex, expect_success};
use ams_results::Result;
use ams_sm::ServiceName;
use ams_svc_user::OwnedHandle;

/// How many services the modules can stand in front of.
const MAX_SERVICES: usize = 8;

static QUERIES: QueryServer<MAX_SERVICES> = QueryServer::new();

/// Puts this program between a service and its clients, and answers the queries on a thread that all
/// modules share. See [`QueryServer::install`].
#[doc(alias = "RegisterMitmServer")]
pub fn install_mitm(name: ServiceName, query: Query) -> Result<OwnedHandle> {
    static THREAD: ThreadStorage<0x4000> = ThreadStorage::new();
    static IS_RUNNING: Mutex<bool> = Mutex::new(false);
    let mut is_running = IS_RUNNING.lock();
    if !*is_running {
        let options = system::MITM_SF_QUERY_SERVER_PROCESS_THREAD.options();
        // The program never ends, so nobody waits for the thread.
        core::mem::forget(expect_success(THREAD.spawn(&options, || QUERIES.run())));
        *is_running = true;
    }
    drop(is_running);
    QUERIES.install(name, query)
}
