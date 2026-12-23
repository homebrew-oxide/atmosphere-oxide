// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Client of the service manager, which connects programs to services by name.
//!
//! A program that uses a service:
//!
//! ```no_run
//! # ams_sf::interface! {
//! #     trait IExample(0) => ExampleClient {
//! #         [0] fn command(&self) -> ams_sf::Result;
//! #     }
//! # }
//! use ams_sf::Session;
//! use ams_sm::{ServiceManager, ServiceName};
//!
//! # fn main() -> ams_sf::Result {
//! let services = ServiceManager::open()?;
//! let session = Session::new(services.get_service(ServiceName::new("example"))?)?;
//! ExampleClient::from(session).command()?;
//! # Ok(())
//! # }
//! ```
//!
//! A program that is a service registers the name and gives the port to a server, as in
//! `SERVER.register_object(services.register_service(NAME, MAX_SESSIONS, false)?, object)`.

#![no_std]
#![forbid(unsafe_code)]

mod client;
mod interface;
mod types;

pub use client::{Manager, ServiceManager};
pub use interface::{
    IManagerInterface, IUserInterface, ManagerInterfaceClient, UserInterfaceClient,
};
pub use types::{MitmProcessInfo, OverrideFlags, OverrideStatus, ServiceName};
