// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory of the secure monitor, and the secrets that protect it during the
//! sleep.

use ams_crypto::constant_time_eq;
use ams_exo_boot::key_slots;
use ams_exo_se::{AesBlock, AesKeySlot, KeySize, Output, RsaKeySlot};
use ams_exo_soc::pmc::SecureRegister;
use ams_reg::{Register, Registers};
use ams_tegra::pmc::{self, Pmc};

use crate::{Devices, Platform};

/// The keys that the monitor does not load again.
#[doc(alias = "SavedAesKeySlots")]
const SAVED_KEYS: [AesKeySlot; 6] = [
    key_slots::TZRAM_SAVE_KEK,
    key_slots::RANDOM_FOR_USER_WRAP,
    key_slots::RANDOM_FOR_KEY_STORAGE_WRAP,
    key_slots::DEVICE_MASTER,
    key_slots::MASTER,
    key_slots::DEVICE,
];

const KEY_SOURCE: [Register<Pmc>; 4] = [
    pmc::SECURE_SCRATCH24,
    pmc::SECURE_SCRATCH25,
    pmc::SECURE_SCRATCH26,
    pmc::SECURE_SCRATCH27,
];
const CMAC: [Register<Pmc>; 4] = [
    pmc::SECURE_SCRATCH112,
    pmc::SECURE_SCRATCH113,
    pmc::SECURE_SCRATCH114,
    pmc::SECURE_SCRATCH115,
];

impl<P: Platform> Devices<'_, P> {
    /// Decrypts the memory of the monitor, and destroys the secrets that are
    /// necessary for it. Only Erista needs this.
    ///
    /// # Panics
    ///
    /// Panics if the encrypted memory has changed.
    #[doc(alias = "RestoreSecureMonitorToTzramErista")]
    #[doc(alias = "RestoreEncryptedTzram")]
    pub(crate) fn restore_secure_memory(&mut self) {
        self.clear_unsaved_keys();

        let key_source = self.read_block(&KEY_SOURCE);
        let engine = &mut self.engine;
        engine.clear_aes_key_slot(key_slots::TZRAM_SAVE_KEY);
        engine.set_encrypted_aes_key(
            key_slots::TZRAM_SAVE_KEY,
            key_slots::TZRAM_SAVE_KEK,
            KeySize::Bits256,
            &key_source,
        );
        let data = Output::To {
            output: self.secure_memory,
            input: self.encrypted_memory,
        };
        engine.decrypt_aes_cbc(key_slots::TZRAM_SAVE_KEY, KeySize::Bits256, data, &[0; 16]);
        let mac = engine.aes_cmac(
            key_slots::TZRAM_SAVE_KEY,
            KeySize::Bits256,
            self.secure_memory,
        );
        assert!(
            constant_time_eq(&mac, &self.read_block(&CMAC)),
            "secure memory has changed"
        );

        for register in KEY_SOURCE.into_iter().chain(CMAC) {
            self.power.registers().write(register, 0);
        }
        self.engine.clear_aes_key_slot(key_slots::TZRAM_SAVE_KEK);
        self.engine.clear_aes_key_slot(key_slots::TZRAM_SAVE_KEY);

        // From 4.0.0 on, this does nothing, because the boot processor has lost
        // its access to DRAM. Nintendo does it as well.
        self.encrypted_memory.fill(0);
        self.engine.set_tzram_secure();
    }

    #[doc(alias = "ClearUnsavedSecurityEngineKeySlots")]
    fn clear_unsaved_keys(&mut self) {
        for slot in AesKeySlot::all() {
            if !SAVED_KEYS.contains(&slot) {
                self.engine.clear_aes_key_slot(slot);
            }
            self.engine.clear_aes_key_iv(slot);
        }
        for slot in RsaKeySlot::all() {
            self.engine.clear_rsa_key_slot(slot);
        }
    }

    fn read_block(&self, registers: &[Register<Pmc>; 4]) -> AesBlock {
        let mut block = [0; 16];
        for (word, register) in block.as_chunks_mut().0.iter_mut().zip(registers) {
            *word = self.power.registers().read(*register).to_le_bytes();
        }
        block
    }

    /// Protects the settings of DRAM and the fuses until the next sleep.
    #[doc(alias = "RestoreSecureMonitorToTzram")]
    pub(crate) fn lock_secrets(&self) {
        self.power
            .lock(SecureRegister::DRAM_PARAMETERS | SecureRegister::OTHER);
        self.fuses.lock_programming();
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_se::RSA_KEY_SLOT_COUNT;
    use ams_exo_soc::fuse::registers as fuse_registers;
    use ams_exo_soc::pmc::LockState;

    use super::*;
    use crate::testing::{Console, ICOSA};

    #[test]
    fn restores_the_memory_and_destroys_the_secrets() {
        let console = Console::new(ICOSA);
        let mut memory = console.sleep();
        for slot in 0..16 {
            if slot != key_slots::TZRAM_SAVE_KEK.index() {
                console.engine.set_aes_key(slot, &[slot as u8 + 1; 32]);
            }
        }
        console.devices(&mut memory).restore_secure_memory();
        assert_eq!(memory.secure, Console::secure_memory());
        assert_eq!(memory.encrypted, vec![0; memory.secure.len()]);
        for slot in 0..16 {
            let is_kept = matches!(slot, 10..=13 | 15);
            let expected = if is_kept {
                [slot as u8 + 1; 32]
            } else {
                [0; 32]
            };
            assert_eq!(console.engine.aes_slot(slot).key, expected, "slot {slot}");
        }
        for register in KEY_SOURCE.into_iter().chain(CMAC) {
            assert_eq!(console.pmc.peek(register), 0);
        }
        for slot in 0..RSA_KEY_SLOT_COUNT {
            assert_eq!(console.engine.rsa_slot(slot), ([0; 64], [0; 64]));
        }
        // The last step gives the memory to the secure world.
        let writes = console.bus.take_writes();
        assert_eq!(writes.last(), Some(&("se", 0x004, 0)));
    }

    #[test]
    #[should_panic(expected = "secure memory has changed")]
    fn refuses_memory_that_has_changed() {
        let console = Console::new(ICOSA);
        let mut memory = console.sleep();
        // The MAC has the key of the encryption, so it only finds changes here.
        *memory.encrypted.last_mut().unwrap() ^= 1;
        console.devices(&mut memory).restore_secure_memory();
    }

    #[test]
    #[should_panic(expected = "secure memory has changed")]
    fn refuses_another_mac() {
        let console = Console::new(ICOSA);
        let mut memory = console.sleep();
        let mac = console.pmc.peek(CMAC[3]);
        console.pmc.preset(CMAC[3], mac ^ 0x8000_0000);
        console.devices(&mut memory).restore_secure_memory();
    }

    #[test]
    fn locks_registers_and_fuses() {
        let console = Console::new(ICOSA);
        let mut memory = console.sleep();
        let devices = console.devices(&mut memory);
        devices.lock_secrets();
        for groups in [SecureRegister::DRAM_PARAMETERS, SecureRegister::OTHER] {
            assert_eq!(devices.power.lock_state(groups), LockState::Locked);
        }
        let programming = console.fuses.peek(fuse_registers::DISABLEREGPROGRAM);
        assert_eq!(programming, 1);
    }
}
