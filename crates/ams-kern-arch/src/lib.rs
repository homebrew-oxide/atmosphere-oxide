// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The parts of the kernel that depend on the processor.
//!
//! On the console, [`cpu`], [`cache`], [`context`], [`debug`], [`monitor`],
//! [`sleep`], [`timer`] and [`user`] use the processor. On any other target they simulate one
//! core, so everything that is built on this crate can run in tests. There each
//! thread of the kernel is a thread of the host, but only one of them runs at a
//! time, and the clock only moves when a test moves it. That makes tests of
//! blocking code deterministic.
//!
//! The kernel does not use floating point registers. They belong to the process
//! that ran last until [`context`] saves them.

#![cfg_attr(any(target_os = "none", target_os = "horizon"), no_std)]
#![deny(unsafe_code)]

#[allow(unsafe_code)]
pub mod cache;
pub mod exception;
pub mod gic;
#[allow(unsafe_code)]
mod set_once;
pub mod start;
#[allow(unsafe_code)]
pub mod user;

#[cfg(any(target_os = "none", target_os = "horizon"))]
#[allow(unsafe_code)]
mod aarch64;
#[cfg(any(target_os = "none", target_os = "horizon"))]
use aarch64 as imp;

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
#[allow(unsafe_code)]
mod host;
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
use host as imp;

pub use imp::{context, cpu, debug, monitor, sleep, timer};
pub use set_once::SetOnce;
