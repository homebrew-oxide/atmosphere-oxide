// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_exo_soc::DmaMemory;
use ams_reg::Registers;
use ams_tegra::Switch;
use bitflags::bitflags;

use crate::aes::AES_KEY_SLOT_COUNT;
use crate::execute::Engine;
use crate::registers::{self as regs, Protection, SecurityEngineBlock, State};
use crate::rsa::{RSA_KEY_SLOT_COUNT, RsaKeySizes};

bitflags! {
    /// What is no longer possible with a locked key slot.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[doc(alias = "KeySlotLockFlags")]
    pub struct KeySlotLock: u32 {
        const KEY_READ = 1 << 0;
        const KEY_WRITE = 1 << 1;
        const ORIGINAL_IV_READ = 1 << 2;
        const ORIGINAL_IV_WRITE = 1 << 3;
        const UPDATED_IV_READ = 1 << 4;
        const UPDATED_IV_WRITE = 1 << 5;
        /// Only the secure world can still use the key.
        const KEY_USE = 1 << 6;
        /// The key can only decrypt other keys into slots. Only for Mariko.
        const DST_KEY_TABLE_ONLY = 1 << 7;
        /// The slot is only for the secure world.
        const PER_KEY = 1 << 8;

        #[doc(alias = "KeySlotLockFlags_EristaMask")]
        const ACCESS = 0x7F;
        #[doc(alias = "KeySlotLockFlags_AllReadLock")]
        const ALL_READ = Self::KEY_READ.bits()
            | Self::ORIGINAL_IV_READ.bits()
            | Self::UPDATED_IV_READ.bits();
        #[doc(alias = "KeySlotLockFlags_AllLockKek")]
        const ALL_KEK = 0x1FF;
        #[doc(alias = "KeySlotLockFlags_AllLockKey")]
        const ALL_KEY = Self::ALL_KEK.bits() & !Self::DST_KEY_TABLE_ONLY.bits();
    }
}

/// The security engine, or both of them on Mariko.
#[derive(Debug)]
#[doc(alias = "se")]
pub struct SecurityEngine<R, M> {
    registers: R,
    registers2: Option<R>,
    memory: M,
    pub(crate) rsa_key_sizes: [RsaKeySizes; RSA_KEY_SLOT_COUNT],
    is_interrupt_expected: bool,
}

impl<R, M> SecurityEngine<R, M> {
    /// `registers2` are those of the second engine, which only Mariko has. The
    /// driver takes its presence as a sign for Mariko.
    pub const fn new(registers: R, registers2: Option<R>, memory: M) -> Self {
        Self {
            registers,
            registers2,
            memory,
            rsa_key_sizes: [RsaKeySizes::EMPTY; RSA_KEY_SLOT_COUNT],
            is_interrupt_expected: false,
        }
    }

    pub(crate) const fn registers(&self) -> &R {
        &self.registers
    }

    pub(crate) const fn is_mariko(&self) -> bool {
        self.registers2.is_some()
    }

    pub(crate) const fn engine(&self) -> Engine<'_, R, M> {
        Engine {
            registers: &self.registers,
            memory: &self.memory,
        }
    }

    pub(crate) fn engine2(&self) -> Option<Engine<'_, R, M>> {
        self.registers2.as_ref().map(|registers| Engine {
            registers,
            memory: &self.memory,
        })
    }

    pub(crate) fn engines(&self) -> impl Iterator<Item = Engine<'_, R, M>> {
        core::iter::once(self.engine()).chain(self.engine2())
    }
}

impl<R: Registers<SecurityEngineBlock>, M: DmaMemory> SecurityEngine<R, M> {
    /// # Panics
    ///
    /// Panics if the engine is busy.
    #[doc(alias = "Initialize")]
    pub fn initialize(&self) {
        let state = self.registers.get(regs::STATUS, regs::STATUS_STATE);
        assert!(state == State::Idle, "security engine is busy");
    }

    /// Decides if only the secure world can use the engines.
    #[doc(alias = "SetSecure")]
    pub fn set_secure(&mut self, is_secure: bool) {
        let setting = match is_secure {
            true => Protection::Secure,
            false => Protection::Nonsecure,
        };
        for engine in self.engines() {
            engine.registers.modify(
                regs::SE_SECURITY,
                regs::SECURITY_SOFT_SETTING.value(setting),
            );
            // This makes sure that the write has arrived.
            engine.registers.read(regs::SE_SECURITY);
        }
    }

    #[doc(alias = "SetTzramSecure")]
    pub fn set_tzram_secure(&mut self) {
        self.registers.write(regs::TZRAM_SECURITY, 0);
    }

    /// Makes the locks of single key slots work.
    #[doc(alias = "SetPerKeySecure")]
    pub fn set_per_key_secure(&mut self) {
        self.registers.modify(
            regs::SE_SECURITY,
            regs::SECURITY_PERKEY_SETTING.value(Protection::Secure),
        );
    }

    /// Lets only the secure world save the context of the engines. Only Mariko
    /// has this setting.
    #[doc(alias = "SetContextSaveSecure")]
    pub fn set_context_save_secure(&mut self) {
        if self.is_mariko() {
            for engine in self.engines() {
                engine.registers.modify(
                    regs::SE_SECURITY,
                    regs::SECURITY_CTX_SAVE_TZ_LOCK.value(Protection::Secure),
                );
            }
        }
    }

    /// Turns off the first engine and all of its key slots until the next reset.
    #[doc(alias = "Lockout")]
    pub fn lock_out(&mut self) {
        for slot in 0..AES_KEY_SLOT_COUNT {
            self.registers
                .write(regs::CRYPTO_KEYTABLE_ACCESS.add(slot * 4), 0);
        }
        for slot in 0..RSA_KEY_SLOT_COUNT {
            self.registers
                .write(regs::RSA_KEYTABLE_ACCESS.add(slot * 4), 0);
        }
        self.set_per_key_secure();
        self.registers.modify(
            regs::SE_SECURITY,
            regs::SECURITY_HARD_SETTING.value(Protection::Secure)
                | regs::SECURITY_ENG_DIS.value(Switch::Disable)
                | regs::SECURITY_PERKEY_SETTING.value(Protection::Secure)
                | regs::SECURITY_SOFT_SETTING.value(Protection::Secure),
        );
    }

    /// Turns the interrupt off again. Returns true if an operation that was
    /// started before is done, which means that the caller has to handle its
    /// result.
    #[doc(alias = "HandleInterrupt")]
    pub fn handle_interrupt(&mut self) -> bool {
        self.registers.write(regs::INT_ENABLE, 0);
        core::mem::take(&mut self.is_interrupt_expected)
    }

    #[doc(alias = "SetDoneHandler")]
    pub(crate) fn enable_interrupt(&mut self) {
        self.is_interrupt_expected = true;
        self.registers.write_fields(
            regs::INT_ENABLE,
            regs::INT_ENABLE_SE_OP_DONE.value(Switch::Enable),
        );
    }

    /// # Panics
    ///
    /// Panics if one of the engines had an error.
    #[doc(alias = "ValidateErrStatus")]
    pub fn validate_error_status(&self) {
        for engine in self.engines() {
            engine.validate_error_status();
        }
    }

    /// # Panics
    ///
    /// Panics if the last operation had an error.
    #[doc(alias = "ValidateAesOperationResult")]
    pub fn validate_result(&self) {
        self.engine().validate_result();
    }
}
