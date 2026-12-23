// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The service that shows a crash on the screen and stops the console.
//!
//! - [`ServiceClient`] is a session of `fatal:u`, with which every program can report an error that
//!   it cannot go on with.
//! - [`PrivateServiceClient`] is a session of `fatal:p`, which tells other parts of the system about
//!   the error.
//! - [`CpuContext`] has the registers and the callers of the thread that crashed.
//! - The traits with an `I` are the interfaces, for the server.

#![no_std]
#![forbid(unsafe_code)]

mod context;
mod interface;

pub use context::{Architecture, CpuContext, STACK_TRACE_DEPTH_MAX, aarch32, aarch64};
pub use interface::{
    HashedTraceContext, IPrivateService, IService, Policy, PrivateServiceClient, ServiceClient,
};
