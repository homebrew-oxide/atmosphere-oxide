// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// Returns the integer that has the bytes of `code` in memory order.
#[doc(alias = "FourCC")]
pub const fn four_cc(code: &[u8; 4]) -> u32 {
    u32::from_ne_bytes(*code)
}

/// Returns the integer that has the bytes of `code` in reverse memory order.
#[doc(alias = "ReverseFourCC")]
pub const fn reverse_four_cc(code: &[u8; 4]) -> u32 {
    four_cc(code).swap_bytes()
}
