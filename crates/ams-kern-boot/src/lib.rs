// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the kernel and its loader do before the kernel has its memory.
//!
//! The [`loader`] moves the kernel to its place, maps it at a random address and
//! shuffles its pages. The kernel then maps its other memory with the same
//! [page tables](tables) and [pages](pages), see [`arrangement`].
//!
//! All of this only works with physical addresses. A [`machine::Machine`] stands
//! for the memory and the processor, so it can run in tests.

#![cfg_attr(any(target_os = "none", target_os = "horizon"), no_std)]
#![deny(unsafe_code)]

pub mod arrangement;
pub mod board;
pub mod image;
pub mod loader;
pub mod machine;
pub mod pages;
#[cfg(any(target_os = "none", target_os = "horizon"))]
#[allow(unsafe_code)]
pub mod physical;
pub mod relocation;
pub mod tables;
#[cfg(test)]
mod testing;
