// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console for the tests, which records what happens to its registers.

use std::vec::Vec;

use ams_exo_mock::{Block, Bus, Clock, Event};
use ams_exo_se::SecurityEngine;
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_se_model::{ModelMemory, SecurityEngineModel};
use ams_reg::Register;
use ams_tegra::{clkrst, flow_ctlr, pmc};

use crate::platform::{Devices, Location, Platform};

/// The names of the blocks with their addresses, and whether the registers have
/// something in them from the start.
const BLOCKS: [(&str, u32, bool); 16] = [
    ("apb_misc", 0x7000_0000, true),
    ("bus", 0x6000_C000, true),
    ("clk_rst", 0x6000_6000, true),
    ("compositor", 0x5434_0000, true),
    ("display", 0x5420_0000, true),
    ("flow", 0x6000_7000, true),
    ("fuse", 0x7000_F800, false),
    ("gpio", 0x6000_D000, true),
    ("i2c1", 0x7000_C000, false),
    ("i2c5", 0x7000_D000, false),
    ("i2s", 0x702D_1000, true),
    ("mc", 0x7001_9000, true),
    ("pmc", 0x7000_E400, true),
    ("sysctr0", 0x700F_0000, true),
    ("timer", 0x6000_5000, false),
    ("vectors", 0x6000_F000, true),
];
const FUSE: u32 = 0x7000_F800;

/// The consoles, with the word of the fuses that tells them apart.
#[derive(Clone, Copy)]
#[repr(u32)]
pub enum Model {
    Icosa = 1 << 2,
    Calcio = 1 << 8,
    Iowa = 1 << 16,
    Hoag = 1 << 17,
    Aula = 1 << 18,
}

pub struct TestPlatform {
    pub bus: Bus,
    pub engine_model: SecurityEngineModel,
    engine_memory: ModelMemory,
    /// Addresses and values of registers.
    presets: Vec<(u32, u32)>,
}

impl Platform for TestPlatform {
    type Io<B: ams_reg::Block> = Block<B>;
    type Memory = ModelMemory;
    type Timer = Clock;

    fn registers<B: ams_reg::Block>(&self, location: Location<B>) -> Block<B> {
        let address = location.address() as u32;
        let (name, _, is_filled) = BLOCKS
            .into_iter()
            .find(|block| block.1 == address)
            .expect("the block has a name");
        let block = self.bus.block::<B>(name);
        for offset in (0..B::SIZE).step_by(4) {
            let place = address + offset as u32;
            let preset = self.presets.iter().find(|preset| preset.0 == place);
            let value = match preset {
                Some((_, value)) => *value,
                None if is_filled => place.wrapping_mul(0x9E37_79B1),
                None => 0,
            };
            block.preset(Register::<B>::new(offset), value);
        }
        if name.starts_with("i2c") {
            // The controller has loaded its settings.
            let config_load = ams_tegra::i2c::CONFIG_LOAD.offset();
            block.on_write(Register::new(config_load), |_| 0);
        }
        block
    }

    fn timer(&self) -> Clock {
        self.bus.timer()
    }
}

impl TestPlatform {
    pub fn new(model: Model) -> Self {
        let bus = Bus::new();
        let engine_memory = ModelMemory::new();
        let private_key = (0..4).map(|index| (FUSE + 0x1A4 + index * 4, u32::MAX));
        Self {
            engine_model: SecurityEngineModel::new(&bus, "engine", &engine_memory),
            engine_memory,
            bus,
            presets: private_key.chain([(FUSE + 0x1D8, model as u32)]).collect(),
        }
    }

    pub fn preset(mut self, address: u32, value: u32) -> Self {
        self.presets.retain(|preset| preset.0 != address);
        self.presets.push((address, value));
        self
    }

    pub fn engine(&self) -> SecurityEngine<Block<SecurityEngineBlock>, ModelMemory> {
        let registers = self.engine_model.registers();
        SecurityEngine::new(registers, None, self.engine_memory.clone())
    }

    /// The devices, with a main processor that can start.
    pub fn devices(&self) -> Devices<Self> {
        let devices = Devices::new(self);
        let clocks = devices.clocks.registers();
        clocks.on_write(clkrst::PLLX_BASE, |value| value | (value >> 30 & 1) << 27);
        let repaired = |value| value | 1 << 1;
        devices.flow.on_write(flow_ctlr::RAM_REPAIR, repaired);

        devices.power.preset(pmc::PWRGATE_STATUS, 0);
        devices.power.preset(pmc::PWRGATE_TOGGLE, 0);
        let power = devices.power.clone();
        devices.power.on_write(pmc::PWRGATE_TOGGLE, move |value| {
            let status = power.peek(pmc::PWRGATE_STATUS) | 1 << (value & 0x1F);
            power.preset(pmc::PWRGATE_STATUS, status);
            value & !(1 << 8)
        });
        devices
    }

    /// Compares the number and a hash of all writes and waits so far with those
    /// of upstream's code, from a build for a computer. The writes to the
    /// security engine do not count.
    #[track_caller]
    pub fn check(&self, count: usize, hash: u64) {
        let words: Vec<u32> = self
            .bus
            .take()
            .into_iter()
            .filter_map(|event| match event {
                Event::Write("engine", ..) => None,
                Event::Write(name, offset, value) => {
                    let block = BLOCKS.iter().find(|block| block.0 == name).unwrap();
                    Some([block.1 + offset as u32, value])
                }
                Event::Wait(us) => Some([0, us]),
                Event::Mark(_) => unreachable!(),
            })
            .flatten()
            .collect();
        let actual = words
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .fold(0xCBF2_9CE4_8422_2325, |hash: u64, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3)
            });
        assert_eq!((words.len() / 2, actual), (count, hash));
    }
}
