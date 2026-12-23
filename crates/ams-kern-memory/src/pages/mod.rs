// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Pages of physical memory, and who uses them.

#![forbid(unsafe_code)]

pub(crate) mod bitmap;
pub mod buffer;
pub mod dynamic;
pub mod group;
pub(crate) mod heap;
pub mod manager;
