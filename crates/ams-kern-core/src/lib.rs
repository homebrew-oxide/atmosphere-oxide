// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Decisions of the kernel without hardware.
//!
//! This crate has the parts of the kernel that only compute: which thread runs,
//! who waits for what, how memory is divided and what a process may do. None of
//! it needs `unsafe` code, touches a register or blocks, so all of it is tested
//! on the host.
//!
//! State that upstream spreads over objects with intrusive lists is in arenas
//! here, see [`arena`]. A method that takes `&mut self` is called with the lock
//! held that protects the value.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod address;
pub mod arena;
pub mod capabilities;
pub mod cpu;
pub mod handle_table;
pub mod memory;
pub mod page_table;
mod priority_queue;
pub mod queue;
pub mod resource;
pub mod scheduler;
mod tree;
