// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The server of the service `htcs`, sockets that are on a development computer.
//!
//! A program has an [`HtcsService`] with the connection, and an [`HtcsManager`] as the object of the
//! service:
//!
//! ```no_run
//! use ams_htc::Observer;
//! use ams_htc::rpc::TaskTable;
//! use ams_htclow::{Manager, ManagerMemory};
//! use ams_htcs_server::*;
//! use ams_sf::Object;
//! use ams_sm::ServiceManager;
//! use ams_tma::IHtcsManager;
//!
//! static HTCLOW_MEMORY: ManagerMemory = ManagerMemory::new();
//! static HTCLOW: Manager = Manager::new(&HTCLOW_MEMORY);
//! static TASKS: TaskTable = TaskTable::new();
//! static OBSERVER: Observer = Observer::new();
//! static MEMORY: HtcsMemory = HtcsMemory::new();
//! static SERVICE: HtcsService = HtcsService::new(&HTCLOW, &TASKS, &MEMORY, &OBSERVER);
//! static MANAGER: HtcsManager = HtcsManager::new(&SERVICE);
//! static SERVER: HtcsServer = HtcsServer::new();
//!
//! # fn main() -> ams_sf::Result {
//! SERVICE.start();
//! let services = ServiceManager::open()?;
//! let port = services.register_service(SERVICE_NAME, MAX_SESSIONS as u32, false)?;
//! SERVER.register_object(port, Object::<dyn IHtcsManager>::from_static(&MANAGER));
//! // Upstream does this on eight threads.
//! SERVER.run();
//! # Ok(())
//! # }
//! ```

#![no_std]
#![forbid(unsafe_code)]

mod calls;
mod error;
mod objects;
mod service;
mod transfer;

pub use objects::{HtcsManager, HtcsServer, MAX_SESSIONS, SERVICE_NAME};
pub use service::{HtcsMemory, HtcsService};
