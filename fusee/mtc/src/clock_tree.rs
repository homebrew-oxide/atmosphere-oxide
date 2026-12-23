// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The delay of the clock inside of the memory changes with the temperature. The
//! memory has oscillators that show it, so that the controller can follow.

use ams_exo_soc::fuse::SocType;
use bytemuck::{Pod, Zeroable};

/// The delay for each channel, rank and half of the lines, in picoseconds.
pub(crate) type ClockTree = [[[u32; 2]; 2]; 2];

/// Calls `visit` with the indices of all delays for the given ranks.
fn for_each(ranks: impl Iterator<Item = usize>, mut visit: impl FnMut(usize, usize, usize)) {
    for rank in ranks {
        for channel in 0..2 {
            visit(channel, rank, 0);
            visit(channel, rank, 1);
        }
    }
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct Averages {
    /// In parts of [`PRECISION`]. While there are samples coming in, this is
    /// their sum.
    #[doc(alias = "ptfv_dqsosc_movavg")]
    pub(crate) delays: ClockTree,
    #[doc(alias = "ptfv_write_samples")]
    pub(crate) write_samples: u32,
    #[doc(alias = "ptfv_dvfs_samples")]
    pub(crate) samples: u32,
    #[doc(alias = "ptfv_movavg_weight")]
    weight: u32,
    /// Bit 0 allows to start with the averages of another speed.
    #[doc(alias = "ptfv_config_ctrl")]
    pub(crate) control: u32,
}

#[doc(alias = "MOVAVG_PRECISION_FACTOR")]
const PRECISION: u32 = 100;

/// The speed of the memory while its oscillators run, and for how long they do.
#[derive(Clone, Copy)]
pub(crate) struct Oscillators {
    pub(crate) rate_khz: u32,
    /// In the unit of mode register 23.
    pub(crate) run_clocks: u32,
}

impl Oscillators {
    #[doc(alias = "ActualOscClocks")]
    fn clocks(self) -> u32 {
        match self.run_clocks {
            clocks @ ..0x40 => clocks * 16,
            0x40..0x80 => 0x800,
            0x80..0xC0 => 0x1000,
            _ => 0x2000,
        }
    }

    pub(crate) fn time_us(self) -> u32 {
        2 + 1000 * self.clocks() / self.rate_khz
    }

    /// Converts what an oscillator counted to a delay.
    fn delay(self, soc_type: SocType, count: u32) -> u32 {
        let rate_mhz = self.rate_khz / 1000;
        let delay = if soc_type == SocType::Mariko {
            (1000 * ((1000 * self.clocks()) / rate_mhz)).checked_div(2 * count)
        } else {
            (1_000_000 * self.clocks()).checked_div(rate_mhz * 2 * count)
        };
        // This is what a division by zero gives in upstream's build.
        delay.unwrap_or(u32::MAX)
    }
}

/// The delays that belong to one timing.
pub(crate) struct Delays<'a> {
    pub(crate) averages: &'a mut Averages,
    pub(crate) current: &'a mut ClockTree,
    pub(crate) trained: &'a mut ClockTree,
    pub(crate) rate_khz: u32,
    pub(crate) tree_margin: u32,
}

impl Delays<'_> {
    /// Adds a sample for one rank. `counts` has the channels and the halves.
    #[doc(alias = "__INCREMENT_PTFV")]
    pub(crate) fn add(
        &mut self,
        soc_type: SocType,
        oscillators: Oscillators,
        rank: usize,
        counts: [[u32; 2]; 2],
    ) {
        for_each(rank..=rank, |channel, rank, half| {
            let delay = oscillators.delay(soc_type, counts[channel][half]);
            let sum = &mut self.averages.delays[channel][rank][half];
            *sum = sum.wrapping_add(delay.wrapping_mul(PRECISION));
        });
    }

    /// Lets a sample for one rank change the averages by its weight.
    #[doc(alias = "__WEIGHTED_UPDATE_PTFV")]
    pub(crate) fn weigh(
        &mut self,
        soc_type: SocType,
        oscillators: Oscillators,
        rank: usize,
        counts: [[u32; 2]; 2],
    ) {
        let weight = self.averages.weight;
        for_each(rank..=rank, |channel, rank, half| {
            let delay = oscillators.delay(soc_type, counts[channel][half]);
            let average = &mut self.averages.delays[channel][rank][half];
            let sum = delay.wrapping_mul(PRECISION);
            *average = sum.wrapping_add(average.wrapping_mul(weight)) / (weight + 1);
        });
    }

    /// Turns sums into averages.
    #[doc(alias = "__AVERAGE_PTFV")]
    #[doc(alias = "__AVERAGE_WRITE_PTFV")]
    pub(crate) fn divide(&mut self, ranks: usize, samples: u32) {
        for_each(0..ranks, |channel, rank, half| {
            self.averages.delays[channel][rank][half] /= samples;
        });
    }

    /// Takes over the averages that are far enough from the current delays, or
    /// all of them. Returns the largest change that it found.
    #[doc(alias = "UpdateClockTreeDelay")]
    pub(crate) fn settle(&mut self, soc_type: SocType, ranks: usize, all: bool) -> u32 {
        let mut largest = 0;
        for_each(0..ranks, |channel, rank, half| {
            let average = self.averages.delays[channel][rank][half] / PRECISION;
            let current = &mut self.current[channel][rank][half];
            let change = current.wrapping_sub(average).cast_signed();
            // Upstream is off by one for the first delay on Mariko.
            let inexact = soc_type == SocType::Mariko && (channel, rank, half) == (0, 0, 0);
            let change = if inexact && change < 0 {
                !change.cast_unsigned()
            } else {
                change.unsigned_abs()
            };
            largest = largest.max(change);
            if all || taps(change, self.rate_khz) > self.tree_margin {
                *current = average;
            }
        });
        largest
    }

    /// Returns how many steps of the output delay the clock has moved since the
    /// training, for each channel and half.
    pub(crate) fn drift(&self, rank: usize) -> [[u32; 2]; 2] {
        let rate_mhz = (self.rate_khz / 1000).cast_signed();
        core::array::from_fn(|channel| {
            core::array::from_fn(|half| {
                let current = self.current[channel][rank][half];
                let change = current.wrapping_sub(self.trained[channel][rank][half]);
                let change = change.wrapping_mul(128).cast_signed();
                (change.wrapping_mul(rate_mhz) / 1_000_000).cast_unsigned()
            })
        })
    }
}

/// Converts a delay to steps of the output delay.
pub(crate) fn taps(delay: u32, rate_khz: u32) -> u32 {
    delay.wrapping_mul(128).wrapping_mul(rate_khz / 1000) / 1_000_000
}
