// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Field names are upstream's in snake case, with an underscore before each
//! word that starts with a capital letter.

mod erista;
mod mariko;

use bytemuck::{Pod, Zeroable};

pub use erista::EristaSdramParams;
pub use mariko::MarikoSdramParams;

#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[doc(alias = "BootMemoryType")]
pub struct MemoryType(pub u32);

impl MemoryType {
    pub const NONE: Self = Self(0);
    pub const LPDDR2: Self = Self(1);
    pub const DDR3: Self = Self(2);
    pub const LPDDR4: Self = Self(3);
}
