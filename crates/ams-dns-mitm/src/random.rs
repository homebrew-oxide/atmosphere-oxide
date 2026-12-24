// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// The numbers for tests with random data.
pub struct Random(pub u32);

impl Random {
    /// Returns a number below `limit`.
    pub fn next(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (self.0 >> 16) as usize % limit
    }
}
