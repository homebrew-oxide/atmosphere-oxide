// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Settings of the system and facts from the factory.
//!
//! - [`Settings`] is a session of `set`, which every program may use.
//! - [`SystemSettings`] is a session of `set:sys`. It also has the settings for developers, which
//!   have a name and a key.
//! - [`FactorySettings`] is a session of `set:cal`.
//! - The traits with an `I` are the interfaces, for services in between. They have the commands that
//!   system modules use, not all that exist.

#![no_std]
#![forbid(unsafe_code)]

mod client;
mod interface;
mod language;
mod types;

pub use client::{FactorySettings, Settings, SystemSettings};
pub use interface::*;
pub use language::{Language, LanguageCode};
pub use types::*;
