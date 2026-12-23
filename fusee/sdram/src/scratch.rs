// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Saves the memory settings in registers that keep their content in sleep.
//!
//! The boot ROM reads them to start the memory when the console wakes up. It
//! expects each bit in a fixed place.

use core::mem::offset_of;

use ams_exo_boot::{EristaSdramParams, MarikoSdramParams};
use ams_reg::{Register, Registers};
use ams_tegra::pmc::{Pmc, SCRATCH2, SCRATCH3, SCRATCH4, SCRATCH35, SCRATCH36};

use crate::SdramParams;
use crate::tables::{erista_scratch, mariko_scratch};

/// A register and the parts of it that come from parameters.
pub(crate) struct Group {
    pub(crate) register: Register<Pmc>,
    pub(crate) bits: &'static [Bits],
}

/// A range of bits that goes from a parameter to a register.
///
/// The tables have about 2000 of them, so the places share one half word.
#[derive(Clone, Copy)]
pub(crate) struct Bits {
    word: u16,
    /// The lowest bit in the parameter, the lowest bit in the register and the
    /// number of bits minus one, with 5 bits each.
    places: u16,
}

impl Bits {
    /// Both ranges are given as the highest and the lowest bit.
    pub(crate) const fn new(offset: usize, source: (u16, u16), destination: (u16, u16)) -> Self {
        assert!(source.0 < 32 && source.1 <= source.0);
        assert!(destination.0 < 32 && destination.1 <= destination.0);
        assert!(source.0 - source.1 == destination.0 - destination.1);
        Self {
            word: (offset / size_of::<u32>()) as u16,
            places: source.1 | destination.1 << 5 | (source.0 - source.1) << 10,
        }
    }

    /// Puts the bits into the value of the register.
    fn copy(self, words: &[u32], register: &mut u32) {
        let source = self.places & 0x1F;
        let destination = self.places >> 5 & 0x1F;
        let mask = u32::MAX >> (31 - (self.places >> 10));
        let value = words[usize::from(self.word)] >> source & mask;
        *register = *register & !(mask << destination) | value << destination;
    }
}

/// Makes the groups from `REGISTER { parameter[high:low] => [high:low] }`.
macro_rules! scratch {
    ($params:ty; $($register:ident { $(
        $field:ident[$source_high:literal:$source_low:literal]
            => [$high:literal:$low:literal]
    ),+ $(,)? })+) => {
        &[$($crate::scratch::Group {
            register: $register,
            bits: &[$($crate::scratch::Bits::new(
                core::mem::offset_of!($params, $field),
                ($source_high, $source_low),
                ($high, $low),
            )),+],
        }),+]
    };
}
pub(crate) use scratch;

/// The clock of the memory. Unlike the others, these registers are only written.
///
/// Its parameters are in the same place for both SoCs.
static PLL_M: &[Group] = scratch! { EristaSdramParams;
    SCRATCH2 {
        pll_m_input_divider[7:0] => [7:0],
        pll_m_feedback_divider[7:0] => [15:8],
        pll_m_post_divider[4:0] => [20:16],
        pll_mkvco[0:0] => [17:17],
        pll_mkcp[1:0] => [19:18],
    }
    SCRATCH35 { pll_m_setup_control[15:0] => [15:0] }
    SCRATCH3 {
        pll_m_input_divider[7:0] => [7:0],
        pll_mkvco[0:0] => [21:21],
        pll_mkcp[1:0] => [23:22],
    }
    SCRATCH36 { pll_m_setup_control[23:0] => [23:0] }
    SCRATCH4 { pll_m_stable_time[9:0] => [9:0], pll_m_stable_time[21:0] => [31:10] }
};

const _: () = assert!(
    offset_of!(EristaSdramParams, pll_m_input_divider)
        == offset_of!(MarikoSdramParams, pll_m_input_divider)
        && offset_of!(EristaSdramParams, pll_mkvco) == offset_of!(MarikoSdramParams, pll_mkvco)
);

/// Where the boot ROM keeps [`swizzle_rank_byte_encode`] while it starts the
/// memory.
const BOOT_ROM_SWIZZLE_RANK_BYTE_ENCODE: u32 = 0x4000_0DD8;

/// Has a bit for each byte lane that is set if its two bit groups are swapped.
/// The lanes of rank 1 follow those of rank 0.
fn swizzle_rank_byte_encode(swizzles: [u32; 8]) -> u32 {
    let is_swapped = |swizzle: u32| swizzle >> 24 & 7 > swizzle >> 28 & 7;
    let lanes = swizzles.into_iter().enumerate();
    lanes.fold(0, |bits, (lane, swizzle)| {
        bits | u32::from(is_swapped(swizzle)) << lane
    })
}

/// Makes the changes that only the boot ROM needs.
macro_rules! prepare {
    ($params:ident) => {
        $params.mc_generalized_carveout1_cfg0 = 0;
        $params.mc_generalized_carveout2_cfg0 = 0;
        $params.mc_generalized_carveout3_cfg0 = 0;
        $params.mc_generalized_carveout4_cfg0 = 0;
        $params.mc_generalized_carveout5_cfg0 = 0;

        $params.emc_bct_spare2 = BOOT_ROM_SWIZZLE_RANK_BYTE_ENCODE;
        $params.emc_bct_spare3 = swizzle_rank_byte_encode([
            $params.emc_swizzle_rank0_byte0,
            $params.emc_swizzle_rank0_byte1,
            $params.emc_swizzle_rank0_byte2,
            $params.emc_swizzle_rank0_byte3,
            $params.emc_swizzle_rank1_byte0,
            $params.emc_swizzle_rank1_byte1,
            $params.emc_swizzle_rank1_byte2,
            $params.emc_swizzle_rank1_byte3,
        ]);
    };
}

/// Changes `params` to what the boot ROM needs and saves them.
#[doc(alias = "SaveSdramParamsToScratch")]
pub(crate) fn save(pmc: &impl Registers<Pmc>, params: &mut SdramParams) {
    let groups = match params {
        SdramParams::Erista(params) => {
            prepare!(params);
            erista_scratch::SCRATCH
        }
        SdramParams::Mariko(params) => {
            prepare!(params);
            mariko_scratch::SCRATCH
        }
    };

    let words = params.words();
    for group in groups {
        write(pmc, group, words, pmc.read(group.register));
    }
    for group in PLL_M {
        let is_scratch3 = group.register == SCRATCH3;
        write(pmc, group, words, if is_scratch3 { 0x3E << 8 } else { 0 });
    }
}

fn write(pmc: &impl Registers<Pmc>, group: &Group, words: &[u32], mut value: u32) {
    for bits in group.bits {
        bits.copy(words, &mut value);
    }
    pmc.write(group.register, value);
}
