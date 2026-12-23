// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Loader: turns the files of a program into a process.
//!
//! - [`ProcessManager`] is a session of `ldr:pm`, which creates processes.
//! - [`Shell`] and [`DebugMonitor`] set the arguments of programs.
//! - The traits with an `I` are the interfaces, for the server and for programs in between.
//! - [`NsoHeader`], [`Npdm`], [`Acid`] and [`Aci`] are the headers in the files of a program.

#![no_std]
#![forbid(unsafe_code)]

mod client;
mod interface;
mod npdm;
mod nso;
mod types;

pub use client::{DebugMonitor, ProcessManager, Shell};
pub use interface::*;
pub use npdm::{
    Aci, Acid, AcidFlags, Npdm, NpdmFlags0, NpdmFlags1, PoolPartition, ProcessAddressSpace,
};
pub use nso::{NsoFlags, NsoHeader, Segment, SegmentInfo};
pub use types::{
    AccessControl, CreateProcessFlags, ModuleInfo, PinId, ProgramArguments, ProgramAttributes,
    ProgramInfo, ProgramInfoFlags,
};
