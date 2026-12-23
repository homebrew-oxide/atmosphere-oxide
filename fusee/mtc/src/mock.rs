// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A memory controller that answers like one that works.

extern crate std;

use std::cell::Cell;

use ams_exo_mock::{Block, Bus, Clock, Event};
use ams_reg::{Register, Registers};
use ams_tegra::clkrst::{self, ClkRst};
use ams_tegra::emc::{self, Emc};
use ams_tegra::mc::{self, Mc};
use ams_util::Timer;

use crate::TrainingHardware;

/// Changes to the memory and its timing, to see more than what upstream's
/// timings ask for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Variant(u32);

pub(crate) const VARIANTS: [Variant; 32] = {
    let mut variants = [Variant(0); 32];
    let mut index = 0;
    while index < variants.len() {
        variants[index] = Variant(index as u32);
        index += 1;
    }
    variants
};

impl Variant {
    pub(crate) const CORRECTIONS: [u32; 12] = {
        let mut corrections = [0; 12];
        let mut index = 0;
        while index < corrections.len() {
            let sign = index as u32 % 2;
            corrections[index] = (index as u32 * 7 + 3) | sign << 31;
            index += 1;
        }
        corrections
    };

    pub(crate) fn has_two_ranks(self) -> bool {
        self.0 & 1 != 0
    }

    pub(crate) fn trains_everything(self) -> bool {
        self.0 & 2 != 0
    }

    pub(crate) fn flips_resistor(self) -> bool {
        self.0 & 4 != 0
    }

    pub(crate) fn changes_options(self) -> bool {
        self.0 & 8 != 0
    }

    /// The second channel never says that its clock has changed.
    fn loses_interrupt(self) -> bool {
        self.0 & 16 != 0
    }
}

pub(crate) struct Hardware {
    pub(crate) bus: Bus,
    clock: Clock,
    clk_rst: Block<ClkRst>,
    mc: Block<Mc>,
    emc: Block<Emc>,
    channels: [Block<Emc>; 2],
}

const BLOCKS: [(&str, u32); 5] = [
    ("clk_rst", 0x6000_6000),
    ("mc", 0x7001_9000),
    ("emc", 0x7001_B000),
    ("emc0", 0x7001_E000),
    ("emc1", 0x7001_F000),
];

impl Hardware {
    pub(crate) fn new(variant: Variant, clock_source: u32) -> Self {
        let bus = Bus::new();
        let [clk_rst, mc, emc, first, second] = BLOCKS;
        let hardware = Self {
            clock: bus.timer(),
            clk_rst: filled(&bus, clk_rst),
            mc: filled(&bus, mc),
            emc: filled(&bus, emc),
            channels: [filled(&bus, first), filled(&bus, second)],
            bus,
        };
        hardware
            .clk_rst
            .preset(clkrst::CLK_SOURCE_EMC, clock_source);
        for pll in [clkrst::PLLM_BASE, clkrst::PLLMB_BASE] {
            hardware.clk_rst.on_write(pll, |value| value | 1 << 27);
        }
        let ranks = variant.has_two_ranks().into();
        hardware.mc.preset(mc::EMEM_ADR_CFG, ranks);

        let [first, second] = &hardware.channels;
        for emc in [&hardware.emc, first, second] {
            emc.preset(emc::EMC_STATUS, 0x0010_0000);
            emc.preset(emc::DIG_DLL_STATUS, 0x0002_8034);
            emc.preset(emc::FBIO_CFG5, 1);
            emc.preset(emc::FBIO_CFG7, 6);
            emc.preset(emc::INTSTATUS, 0x10);
        }
        if variant.loses_interrupt() {
            second.preset(emc::INTSTATUS, 0);
        }
        let channels = hardware.channels.clone();
        hardware.emc.on_write(emc::CFG_DIG_DLL, move |value| {
            for channel in &channels {
                channel.preset(emc::CFG_DIG_DLL, value);
            }
            value
        });
        let channels = hardware.channels.clone();
        let requests = Cell::new(0);
        hardware.emc.on_write(emc::MRR, move |request| {
            requests.set(requests.get() + 1);
            let answers = [0, 1].map(|channel| oscillators(request, requests.get(), channel));
            channels[0].preset(emc::MRR, answers[0]);
            channels[1].preset(emc::MRR, answers[1]);
            answers[0]
        });
        hardware
    }

    pub(crate) fn fingerprint(&self) -> u64 {
        let events = self.bus.take();
        fingerprint(events.into_iter().flat_map(|event| match event {
            Event::Write(name, offset, value) => {
                let block = BLOCKS.iter().find(|block| block.0 == name).unwrap();
                [block.1 + offset as u32, value]
            }
            Event::Wait(us) => [0, us],
            Event::Mark(_) => [1, 0],
        }))
    }
}

/// Returns a block with something else in each register, so that it shows if a
/// result comes from the wrong one.
fn filled<B: ams_reg::Block>(bus: &Bus, (name, address): (&'static str, u32)) -> Block<B> {
    let block = bus.block(name);
    for offset in (0..B::SIZE).step_by(4) {
        let value = (address + offset as u32).wrapping_mul(0x9E37_79B1);
        block.preset(Register::<B>::new(offset), value);
    }
    block
}

/// Returns a part of what the oscillators counted, which changes all the time.
fn oscillators(request: u32, count: u32, channel: u32) -> u32 {
    if request >> 16 & 0xFF == 19 {
        0x0A0B ^ (0x0101 * ((count / 2 + channel) % 4))
    } else {
        (count * 0x1D35 + channel * 0x111) & 0xFFFF
    }
}

pub(crate) fn fingerprint(words: impl IntoIterator<Item = u32>) -> u64 {
    let bytes = words.into_iter().flat_map(u32::to_le_bytes);
    bytes.fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3)
    })
}

/// Makes one number out of the ones for all variants.
pub(crate) fn fold(hashes: [[u64; 2]; 32]) -> u64 {
    fingerprint(
        hashes
            .into_iter()
            .flatten()
            .flat_map(|hash| [hash as u32, (hash >> 32) as u32]),
    )
}

impl Timer for Hardware {
    fn now_us(&self) -> u32 {
        self.clock.now_us()
    }

    fn wait_us(&self, us: u32) {
        self.clock.wait_us(us);
    }
}

impl TrainingHardware for Hardware {
    type Emc = Block<Emc>;

    fn clk_rst(&self) -> &impl Registers<ClkRst> {
        &self.clk_rst
    }

    fn mc(&self) -> &impl Registers<Mc> {
        &self.mc
    }

    fn emc(&self) -> &Block<Emc> {
        &self.emc
    }

    fn emc_channel(&self, channel: usize) -> &Block<Emc> {
        &self.channels[channel]
    }
}
