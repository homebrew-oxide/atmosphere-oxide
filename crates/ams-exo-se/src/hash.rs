// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_exo_soc::DmaMemory;
use ams_reg::Registers;

use crate::SecurityEngine;
use crate::execute::Buffers;
use crate::registers::{
    self as regs, DecryptAlgorithm, Destination, EncryptAlgorithm, Operation, SecurityEngineBlock,
};

pub type Sha256Hash = [u8; 32];

impl<R: Registers<SecurityEngineBlock>, M: DmaMemory> SecurityEngine<R, M> {
    #[doc(alias = "CalculateSha256")]
    pub fn sha256(&mut self, data: &[u8]) -> Sha256Hash {
        let engine = self.engine();
        engine.registers.write_fields(
            regs::CONFIG,
            regs::CONFIG_ENC_MODE.value(regs::MODE_SHA256)
                | regs::CONFIG_ENC_ALG.value(EncryptAlgorithm::Sha)
                | regs::CONFIG_DEC_ALG.value(DecryptAlgorithm::Nop)
                | regs::CONFIG_DST.value(Destination::HashReg),
        );
        engine
            .registers
            .write_fields(regs::SHA_CONFIG, regs::SHA_CONFIG_HW_INIT_HASH.value(1));

        let bit_count = u32::try_from(data.len() * 8).expect("data is too long");
        for register in [regs::SHA_MSG_LENGTH, regs::SHA_MSG_LEFT] {
            engine.registers.write(register, bit_count);
            for word in 1..4 {
                engine.registers.write(register.add(word * 4), 0);
            }
        }
        engine.execute(Operation::Start, Buffers::Input(data));

        let mut hash = [0; 32];
        for (index, bytes) in hash.as_chunks_mut().0.iter_mut().enumerate() {
            let word: u32 = engine.registers.read(regs::HASH_RESULT.add(index * 4));
            *bytes = word.to_be_bytes();
        }
        hash
    }
}
