// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console for the tests, which records what happens to its registers.

use std::cell::RefCell;

use ams_exo_mock::{Block, Bus, Clock, Event};
use ams_exo_se::SecurityEngine;
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_se_model::{ModelMemory, SecurityEngineModel};
use ams_exo_soc::tsec::{FALCON_CPUCTL, FALCON_DMATRFCMD, FALCON_MAILBOX1, KFUSE_STATE};
use ams_fat::{BlockDevice, Buffers, Format, OpenFlags, SECTOR_SIZE, Volume};
use ams_reg::Register;
use ams_results::fs;
use ams_sdmmc::MmcPartition;
use ams_tegra::{clkrst, flow_ctlr, pmc};

use crate::card::Card;
use crate::platform::{BOOT_LOADER_STATE, Devices, Location, Platform, SECURE_MONITOR_STATE};
use crate::storage::Emmc;
use crate::test_images;

/// The names of the blocks with their addresses, and whether the registers have
/// something in them from the start.
const BLOCKS: [(&str, u32, bool); 23] = [
    ("apb_misc", 0x7000_0000, true),
    ("bus", 0x6000_C000, true),
    ("cache", 0x5004_0000, false),
    ("clk_rst", 0x6000_6000, true),
    ("compositor", 0x5434_0000, true),
    ("display", 0x5420_0000, true),
    ("dsi", 0x5430_0000, false),
    ("flow", 0x6000_7000, true),
    ("fuse", 0x7000_F800, false),
    ("gpio", 0x6000_D000, true),
    ("host1x", 0x5000_0000, false),
    ("i2c1", 0x7000_C000, false),
    ("i2c5", 0x7000_D000, false),
    ("i2s", 0x702D_1000, true),
    ("kfuse", 0x7000_FC00, false),
    ("mailbox", 0x4000_0000, false),
    ("mc", 0x7001_9000, true),
    ("mipi_cal", 0x700E_3000, false),
    ("pmc", 0x7000_E400, true),
    ("sysctr0", 0x700F_0000, true),
    ("timer", 0x6000_5000, false),
    ("tsec", 0x5450_0000, false),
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
    has_key_processor: bool,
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
        if name == "tsec" && self.has_key_processor {
            let register = |offset| Register::new(offset);
            block.on_write(register(FALCON_CPUCTL.offset()), |value| value | 1 << 4);
            block.on_write(register(FALCON_DMATRFCMD.offset()), |value| value | 1 << 1);
            block.on_write(register(FALCON_MAILBOX1.offset()), |_| 0xB0B0_B0B0);
        }
        block
    }

    fn timer(&self) -> Clock {
        self.bus.timer()
    }

    fn memory(&self) -> ModelMemory {
        self.engine_memory.clone()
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
            has_key_processor: false,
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
        for pll in [clkrst::PLLC_BASE, clkrst::PLLX_BASE] {
            clocks.on_write(pll, |value| value | (value >> 30 & 1) << 27);
        }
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

        // The secure monitor is ready as soon as it may start.
        let mailbox = devices.mailbox.clone();
        devices.mailbox.on_write(BOOT_LOADER_STATE, move |value| {
            mailbox.preset(SECURE_MONITOR_STATE, value);
            value
        });
        devices
    }

    /// Makes the firmware for the keys work.
    pub fn with_key_processor(self) -> Self {
        let mut platform = self
            .preset(0x5450_0000 + FALCON_DMATRFCMD.offset() as u32, 1 << 1)
            .preset(0x7000_FC00 + KFUSE_STATE.offset() as u32, 3 << 16);
        platform.has_key_processor = true;
        platform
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

/// An SD card in memory.
pub struct TestCard {
    pub data: Vec<u8>,
    pub writes: u32,
    /// Reads of these sectors fail.
    pub damaged: std::ops::Range<u32>,
}

impl TestCard {
    fn range(sector: u32, buffer: &[u8]) -> std::ops::Range<usize> {
        assert!(buffer.len().is_multiple_of(SECTOR_SIZE) && !buffer.is_empty());
        assert!(
            buffer
                .as_ptr()
                .addr()
                .is_multiple_of(Self::BUFFER_ALIGNMENT)
        );
        let start = sector as usize * SECTOR_SIZE;
        start..start + buffer.len()
    }

    /// A card with these files, which are in the root directory if they have no
    /// other. It has 4 MiB after the file system.
    pub fn new(files: &[(&str, &[u8])]) -> Self {
        let mut data = test_images::format(Format::Fat16, 0x1000, 16);
        data.resize(data.len() + (4 << 20), 0xCC);
        let mut card = Self {
            data,
            writes: 0,
            damaged: 0..0,
        };
        let mut buffers = Buffers::new();
        let mut volume = Volume::mount(&mut card, &mut buffers).unwrap();
        for (path, content) in files {
            for (end, _) in path.match_indices('/').skip(1) {
                _ = volume.create_dir(&path[..end]);
            }
            let flags = OpenFlags::WRITE | OpenFlags::CREATE_NEW;
            let mut file = volume.open(path, flags).unwrap();
            volume.write(&mut file, content).unwrap();
            volume.close(file).unwrap();
        }
        volume.unmount().unwrap();
        card.writes = 0;
        card
    }

    pub fn sector_count(&self) -> u32 {
        (self.data.len() / SECTOR_SIZE) as u32
    }

    /// The sector after the file system.
    pub fn free_sector(&self) -> u32 {
        self.sector_count() - (4 << 20) / SECTOR_SIZE as u32
    }

    pub fn put(&mut self, sector: u32, content: &[u8]) {
        self.data[sector as usize * SECTOR_SIZE..][..content.len()].copy_from_slice(content);
    }

    /// Runs with the card, and returns it.
    pub fn with<T>(self, run: impl FnOnce(&mut Card<'_, Self>) -> T) -> (Self, T) {
        let sector_count = self.sector_count();
        let device = RefCell::new(self);
        let mut buffers = Buffers::new();
        let mut card = Card::mount(&device, sector_count, &mut buffers).unwrap();
        let output = run(&mut card);
        (device.into_inner(), output)
    }
}

impl BlockDevice for TestCard {
    type Error = ams_results::Error;

    const BUFFER_ALIGNMENT: usize = 8;

    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> ams_results::Result {
        if self.damaged.contains(&sector) {
            return Err(fs::DATA_CORRUPTED.into());
        }
        buffer.copy_from_slice(&self.data[Self::range(sector, buffer)]);
        Ok(())
    }

    fn write(&mut self, sector: u32, buffer: &[u8]) -> ams_results::Result {
        self.data[Self::range(sector, buffer)].copy_from_slice(buffer);
        self.writes += 1;
        Ok(())
    }
}

/// An eMMC in memory, which ends after the data.
#[derive(Default)]
pub struct TestEmmc {
    pub boot0: Vec<u8>,
    pub user_data: Vec<u8>,
    pub is_started: bool,
}

impl Emmc for TestEmmc {
    fn start(&mut self) -> ams_results::Result {
        self.is_started = true;
        Ok(())
    }

    fn read(
        &mut self,
        partition: MmcPartition,
        sector: u32,
        buffer: &mut [u8],
    ) -> ams_results::Result {
        assert!(self.is_started);
        let data = match partition {
            MmcPartition::UserData => &self.user_data,
            MmcPartition::BootPartition1 => &self.boot0,
            MmcPartition::BootPartition2 => unreachable!(),
        };
        let content = data.get(TestCard::range(sector, buffer));
        buffer.copy_from_slice(content.ok_or(fs::OUT_OF_RANGE)?);
        Ok(())
    }
}
