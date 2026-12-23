// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_reg::{Block, Mmio};

use crate::{IoMapping, PhysicalAddress};

/// Returns access to the registers of `B` at a physical address, or `None` if
/// they are not mapped.
///
/// # Safety
///
/// The registers at `address` must be those of `B`, and the mapping must fulfil
/// the conditions of [`Mmio::new`].
pub unsafe fn map_registers<B: Block>(
    mapping: &impl IoMapping,
    address: PhysicalAddress,
) -> Option<Mmio<B>> {
    let address = mapping.query(address, B::SIZE)?;
    // SAFETY: The caller promises this.
    Some(unsafe { Mmio::new(address) })
}
