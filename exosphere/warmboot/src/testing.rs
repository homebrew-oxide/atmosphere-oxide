// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console that sleeps, with keys that are made up.

use ams_common::TargetFirmware;
use ams_crypto::{Aes256, BlockCipher, CbcEncryptor, Cmac};
use ams_exo_boot::key_slots;
use ams_exo_mock::{Block, Bus, Clock};
use ams_exo_se::SecurityEngine;
use ams_exo_se_model::{ModelMemory, SecurityEngineModel};
use ams_exo_soc::clkrst::ClockController;
use ams_exo_soc::fuse::Fuses;
use ams_exo_soc::fuse::registers::{Fuse, RESERVED_ODM_0};
use ams_exo_soc::i2c::I2cController;
use ams_exo_soc::pmc::PowerController;
use ams_tegra::flow_ctlr;
use ams_tegra::pg_up::{self, PgUp};
use ams_tegra::pmc::{self, Pmc};
use ams_tegra::sb::Sb;
use ams_tegra::timer::Timer;

use crate::{Devices, Metadata, Platform};

/// The words with the hardware type in the fuses.
pub const ICOSA: u32 = 1 << 2;
pub const IOWA: u32 = 1 << 16;

pub const METADATA: Metadata = Metadata {
    magic: Metadata::MAGIC,
    target_firmware: TargetFirmware::CURRENT,
};

const KEY_ENCRYPTION_KEY: [u8; 32] = [0x5A; 32];
const KEY_SOURCE: [u8; 16] = [0xA5; 16];

pub struct Mock;

impl Platform for Mock {
    type Io<B: ams_reg::Block> = Block<B>;
    type Timer = Clock;
    type Memory = ModelMemory;
}

pub struct Memory {
    pub secure: Vec<u8>,
    pub encrypted: Vec<u8>,
}

pub struct Console {
    pub bus: Bus,
    pub engine: SecurityEngineModel,
    pub pmc: Block<Pmc>,
    pub fuses: Block<Fuse>,
    pub system: Block<Sb>,
    pub processor: Block<PgUp>,
    timer: Block<Timer>,
    model_memory: ModelMemory,
}

impl Console {
    pub fn new(hardware_type: u32) -> Self {
        let bus = Bus::new();
        let model_memory = ModelMemory::new();
        let console = Self {
            engine: SecurityEngineModel::new(&bus, "se", &model_memory),
            pmc: bus.block("pmc"),
            fuses: bus.block("fuse"),
            system: bus.block("sb"),
            processor: bus.block("pg_up"),
            timer: bus.block("timer"),
            model_memory,
            bus,
        };
        console.fuses.preset(RESERVED_ODM_0.add(16), hardware_type);
        console.processor.preset(pg_up::TAG, pg_up::TAG_PID_COP);
        console.pmc.preset(pmc::SECURE_SCRATCH34, 0x7C01_2800);
        let power = console.pmc.clone();
        console.pmc.on_write(pmc::PWRGATE_TOGGLE, move |value| {
            let partitions = power.peek(pmc::PWRGATE_STATUS);
            power.preset(pmc::PWRGATE_STATUS, partitions ^ 1 << (value & 0x1F));
            value
        });
        console
    }

    /// What the monitor had in its memory before the sleep.
    pub fn secure_memory() -> Vec<u8> {
        (0..0x100).map(|index| index as u8).collect()
    }

    /// Stores the state of the monitor like the monitor does.
    pub fn sleep(&self) -> Memory {
        let slot = key_slots::TZRAM_SAVE_KEK.index();
        self.engine.set_aes_key(slot, &KEY_ENCRYPTION_KEY);
        let mut key = [0; 32];
        let (block, _) = key.split_first_chunk_mut().unwrap();
        *block = KEY_SOURCE;
        Aes256::new(&KEY_ENCRYPTION_KEY).decrypt_block(block);

        let mut encrypted = Self::secure_memory();
        let mac = Cmac::mac(Aes256::new(&KEY_ENCRYPTION_KEY), &encrypted);
        CbcEncryptor::new(Aes256::new(&key), &[0; 16]).encrypt_blocks(encrypted.as_chunks_mut().0);
        self.store_block(pmc::SECURE_SCRATCH24, &KEY_SOURCE);
        self.store_block(pmc::SECURE_SCRATCH112, &mac);
        Memory {
            secure: vec![0; encrypted.len()],
            encrypted,
        }
    }

    fn store_block(&self, first: ams_reg::Register<Pmc>, block: &[u8; 16]) {
        for (index, word) in block.as_chunks().0.iter().enumerate() {
            self.pmc
                .preset(first.add(index * 4), u32::from_le_bytes(*word));
        }
    }

    pub fn devices<'a>(&'a self, memory: &'a mut Memory) -> Devices<'a, Mock> {
        let bus = &self.bus;
        let flow: Block<_> = bus.block("flow");
        flow.on_write(flow_ctlr::RAM_REPAIR, |value| value | 0b10);
        Devices {
            timer: bus.timer(),
            timer_registers: &self.timer,
            clocks: ClockController::new(bus.block("clkrst")),
            power: PowerController::new(self.pmc.clone()),
            fuses: Fuses::new(self.fuses.clone()),
            i2c5: I2cController::new(bus.block("i2c"), bus.timer()),
            engine: SecurityEngine::new(self.engine.registers(), None, self.model_memory.clone()),
            apb_misc: bus.block("apb"),
            pinmux: bus.block("pinmux"),
            gpio: bus.block("gpio"),
            flow,
            system: self.system.clone(),
            mselect: bus.block("mselect"),
            memory_controller: bus.block("mc"),
            emc: bus.block("emc"),
            vectors: bus.block("evp"),
            processor: self.processor.clone(),
            secure_memory: &mut memory.secure,
            encrypted_memory: &mut memory.encrypted,
        }
    }
}
