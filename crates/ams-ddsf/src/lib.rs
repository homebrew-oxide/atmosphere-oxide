// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the device drivers of system modules have in common.
//!
//! - A driver owns its devices in a [`DeviceMap`], which finds them by their [`DeviceCode`].
//! - A [`Session`] is the right to use a device. Opening the first session of a device powers it on,
//!   and dropping the last one powers it off. A device can restrict who may write to it.
//! - An [`EventLoop`] runs the [`EventHandler`]s of a driver on a thread, usually for interrupts.
//!
//! Upstream links these objects with intrusive lists and casts between base classes. Here each driver
//! has its own types, so there is nothing to register at runtime and nothing allocates.
//!
//! ```
//! use ams_ddsf::{AccessMode, Device, DeviceCode, DeviceMap, Session, SessionCount};
//!
//! struct Fan {
//!     sessions: SessionCount,
//! }
//!
//! impl Device for &Fan {
//!     fn sessions(&self) -> &SessionCount {
//!         &self.sessions
//!     }
//! }
//!
//! static FANS: DeviceMap<Fan, 1> = DeviceMap::new([(
//!     DeviceCode::new(0x3D00_0001),
//!     Fan { sessions: SessionCount::new() },
//! )]);
//!
//! let fan = FANS.find(DeviceCode::new(0x3D00_0001))?;
//! let session = Session::open(fan, AccessMode::READ)?;
//! assert!(session.check_access(AccessMode::WRITE).is_err());
//! # Ok::<(), ams_results::Error>(())
//! ```

#![no_std]
#![forbid(unsafe_code)]

mod device_map;
mod event_loop;
mod session;

pub use ams_dd::DeviceCode;
pub use device_map::DeviceMap;
pub use event_loop::{EventHandler, EventLoop, MAX_EVENT_HANDLERS};
pub use session::{AccessMode, Device, Session, SessionCount};
