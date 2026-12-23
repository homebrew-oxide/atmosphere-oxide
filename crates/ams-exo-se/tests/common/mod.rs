// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

#![allow(dead_code, reason = "not all tests need all of it")]

use ams_exo_mock::{Block, Bus};
use ams_exo_se::SecurityEngine;
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_se_model::{ModelMemory, SecurityEngineModel};

pub struct Setup {
    pub bus: Bus,
    pub memory: ModelMemory,
    pub model: SecurityEngineModel,
    pub second: Option<SecurityEngineModel>,
    pub driver: SecurityEngine<Block<SecurityEngineBlock>, ModelMemory>,
}

impl Setup {
    pub fn erista() -> Self {
        Self::new(false)
    }

    pub fn mariko() -> Self {
        Self::new(true)
    }

    fn new(has_second: bool) -> Self {
        let bus = Bus::new();
        let memory = ModelMemory::new();
        let model = SecurityEngineModel::new(&bus, "se", &memory);
        let second = has_second.then(|| SecurityEngineModel::new_second(&bus, "se2", &memory));
        let registers2 = second.as_ref().map(SecurityEngineModel::registers);
        let driver = SecurityEngine::new(model.registers(), registers2, memory.clone());
        Self {
            bus,
            memory,
            model,
            second,
            driver,
        }
    }
}

pub fn hex(text: &str) -> Vec<u8> {
    let digits = (0..text.len()).step_by(2);
    digits
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}
