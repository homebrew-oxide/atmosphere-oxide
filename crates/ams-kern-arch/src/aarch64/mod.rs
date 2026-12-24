// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

pub mod cache;
pub mod context;
pub mod cpu;
pub mod debug;
#[cfg(not(feature = "qemu-virt"))]
pub mod monitor;
#[cfg(feature = "qemu-virt")]
#[path = "qemu_virt.rs"]
pub mod monitor;
mod registers;
pub mod sleep;
pub mod timer;
pub mod user;
