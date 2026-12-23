// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Setup of the SoC, after a cold boot and after a sleep.

use ams_common::TargetFirmware;
use ams_crypto::constant_time_eq;
use ams_exo_boot::layout::PHYSICAL_TZRAM_PROGRAM_RESET_VECTOR;
use ams_exo_boot::{ErrorInfo, SecureMonitorConfiguration, SecureMonitorStorageConfiguration};
use ams_exo_boot::{key_slots, page_table};
use ams_exo_se::{AesBlock, AesKeySlot, KeySize, RsaKeySlot, StickyBits};
use ams_exo_soc::clkrst::Device;
use ams_exo_soc::fuse::{HardwareType, SocType};
use ams_exo_soc::gic::{HIGHEST_PRIORITY, InterruptMode};
use ams_exo_soc::pmc::SecureRegister;
use ams_reg::Registers;
use ams_tegra::ahb_arbc as ahb;
use ams_tegra::flow_ctlr::{self as flow, HaltCopEventsMode};
use ams_tegra::{InvertedSwitch, State, evp, mc, pmc, sb, sysctr0};
use ams_util::Timer;
use bytemuck::Zeroable;

use crate::Monitor;
use crate::cpu::CORE_COUNT;
use crate::interrupt::{
    ACTIVITY_MONITOR_INTERRUPT, FIQ_INTERRUPT, MARIKO_FATAL_ERROR_INTERRUPT,
    SECURITY_ENGINE_INTERRUPT,
};
use crate::platform::Platform;

/// Interrupts that the monitor handles for itself go to core 3.
const MONITOR_CORE_MASK: u8 = 1 << 3;

/// Where the boot processor ends up if it runs although it must not. Nothing is
/// mapped there.
const BPMP_EXCEPTION_VECTOR: u32 = 0x7D00_0000;

/// The vectors of the boot processor, in the order of [`evp`].
pub(crate) const BPMP_VECTOR_COUNT: usize = 8;

/// Returns what the lock registers of the security engine must have.
#[doc(alias = "ExpectedSeStickyBits")]
fn expected_sticky_bits(soc_type: SocType) -> StickyBits {
    // The bits allow, from the lowest: read the key, write the key, read and
    // write the original IV, read and write the updated IV, use the key. The
    // highest one only lets the key decrypt to other slots.
    const USER: u8 = 0b0110_1010;
    const TEMPORARY: u8 = 0b0010_1010;
    const KEK: u8 = 0b1000_0000;
    const KEY: u8 = 0;
    let mut bits = StickyBits {
        se_security: 1 << 0,
        tzram_security: 0,
        crypto_security_perkey: (1 << (key_slots::USER_LAST.index() + 1)) - 1,
        crypto_keytable_access: [
            USER, USER, USER, USER, USER, USER, KEK, KEK, TEMPORARY, TEMPORARY, KEK, KEY, KEK, KEK,
            KEK, KEK,
        ],
        rsa_security_perkey: 0,
        rsa_keytable_access: [0b010; 2],
    };
    match soc_type {
        SocType::Mariko => bits.se_security |= 1 << 5,
        // Its engine has no such setting for keys.
        _ => bits
            .crypto_keytable_access
            .iter_mut()
            .for_each(|access| *access &= !KEK),
    }
    bits
}

impl<P: Platform> Monitor<P> {
    /// Takes over the configuration from the boot loader and gets the devices
    /// ready that the boot code needs.
    #[doc(alias = "Setup1")]
    #[doc(alias = "InitializeConfigurationContext")]
    pub fn setup_first(&mut self, storage: &SecureMonitorStorageConfiguration) {
        *self.context = Zeroable::zeroed();
        self.context.secmon = SecureMonitorConfiguration::default();
        if storage.is_valid() {
            self.context.secmon = Zeroable::zeroed();
            self.context.secmon.copy_from(storage);
            self.context.emummc = storage.emummc;
        }
        let fuses = &self.devices.fuses;
        self.context
            .secmon
            .set_fuse_info(fuses.hardware_type(), fuses.hardware_state());

        self.setup_log(b"OHAYO\n");
        self.setup_engine_and_interrupts();
    }

    /// Starts the log over and writes `greeting` to it.
    #[doc(alias = "SetupLogForBoot")]
    pub(crate) fn setup_log(&mut self, greeting: &[u8]) {
        let secmon = &self.context.secmon;
        if let Some(port) = secmon.log_port() {
            self.devices.log.initialize(
                port,
                secmon.log_baud_rate,
                secmon.is_log_inverted(),
                &self.devices.pins,
                &self.devices.clocks,
            );
        }
        self.devices.log.send_text(greeting);
        self.devices.log.flush();
    }

    #[doc(alias = "Setup1ForWarmboot")]
    fn setup_engine_and_interrupts(&self) {
        self.devices.engine.initialize();
        self.devices.interrupts.initialize_shared();
    }

    /// Runs zeros through all keys that must survive a sleep.
    #[doc(alias = "GenerateSecurityEngineAesKeySlotTestVector")]
    fn key_slot_test_vector(&mut self) -> AesBlock {
        const KEYS: [AesKeySlot; 5] = [
            key_slots::RANDOM_FOR_USER_WRAP,
            key_slots::RANDOM_FOR_KEY_STORAGE_WRAP,
            key_slots::MASTER,
            key_slots::DEVICE_MASTER,
            key_slots::DEVICE,
        ];
        let engine = &mut self.devices.engine;
        let mut block = [0; 16];
        for key in KEYS.into_iter().chain(KEYS) {
            engine.set_encrypted_aes_key(key_slots::TEMPORARY, key, KeySize::Bits256, &[0; 16]);
            block = engine.decrypt_aes128_block(key_slots::TEMPORARY, &block);
        }
        engine.clear_aes_key_slot(key_slots::TEMPORARY);
        block
    }

    /// Remembers what the keys do, so that the monitor sees if they change
    /// during a sleep.
    #[doc(alias = "SaveSecurityEngineAesKeySlotTestVector")]
    pub fn save_key_slot_test_vector(&mut self) {
        self.key_slot_test_vector = self.key_slot_test_vector();
    }

    /// Brings the SoC into the state in which the normal world gets it.
    ///
    /// # Panics
    ///
    /// Panics if the security engine does not have the expected keys and locks.
    #[doc(alias = "SetupSocSecurity")]
    pub fn setup_soc_security(&mut self) {
        self.devices.clocks.set_fuse_visibility(true);
        self.devices.fuses.set_write_secure_only();
        self.devices.fuses.lock_programming();

        self.devices.engine.set_secure(true);
        let expected = expected_sticky_bits(self.context.secmon.soc_type());
        if !self.devices.engine.validate_sticky_bits(&expected) {
            self.fail(
                ErrorInfo::INVALID_SECURITY_ENGINE_STICKY_BITS,
                "wrong locks in the security engine",
            );
        }
        let test_vector = self.key_slot_test_vector();
        assert!(
            constant_time_eq(&self.key_slot_test_vector, &test_vector),
            "wrong keys in the security engine"
        );

        let engine = &mut self.devices.engine;
        for slot in AesKeySlot::all().take(key_slots::SECMON_START.index()) {
            engine.clear_aes_key_slot(slot);
        }
        engine.clear_aes_key_slot(key_slots::TEMPORARY);
        engine.clear_aes_key_slot(key_slots::SMC);
        for slot in RsaKeySlot::all() {
            engine.clear_rsa_key_slot(slot);
        }

        engine.initialize_random();
        engine.configure_automatic_context_save();
        engine.set_random_key(key_slots::TEMPORARY);
        engine.generate_srk();
        engine.set_random_key(key_slots::TZRAM_SAVE_KEK);

        if self.context.secmon.soc_type() == SocType::Erista {
            self.devices
                .power
                .initialize_random_scratch(|| engine.random_u32());
        }
        self.devices.power.lock(SecureRegister::SRK);

        self.setup_secure_registers();
        self.setup_smmu();
        self.setup_reset_vector();
        self.setup_interrupts();

        if self.is_cold_boot {
            for core in &mut self.cores[1..] {
                core.is_reset_expected = true;
            }
            self.is_cold_boot = false;
        }
    }

    /// Makes all cores start in the monitor, and keeps the normal world from
    /// changing that.
    fn setup_reset_vector(&self) {
        const VECTOR: u32 = PHYSICAL_TZRAM_PROGRAM_RESET_VECTOR;
        self.devices.vectors.write(evp::CPU_RESET_VECTOR, 0);

        let secure_boot = &self.devices.secure_boot;
        secure_boot.write(sb::AA64_RESET_LOW, VECTOR | 1);
        secure_boot.write(sb::AA64_RESET_HIGH, 0);
        secure_boot.write_fields(
            sb::CSR,
            sb::CSR_NS_RST_VEC_WR_DIS.value(InvertedSwitch::Disable),
        );
        // This makes sure that the write has arrived.
        secure_boot.read(sb::CSR);

        // The boot ROM and the warm boot firmware use these.
        let power = &self.devices.power;
        power.registers().write(pmc::SECURE_SCRATCH34, VECTOR);
        power.registers().write(pmc::SECURE_SCRATCH35, 0);
        power.lock(SecureRegister::RESET_VECTOR);
    }

    fn setup_interrupts(&self) {
        let interrupts = &self.devices.interrupts;
        for (interrupt, core_mask) in [
            (SECURITY_ENGINE_INTERRUPT, MONITOR_CORE_MASK),
            (ACTIVITY_MONITOR_INTERRUPT, MONITOR_CORE_MASK),
            // This one gets its target when there is an error.
            (MARIKO_FATAL_ERROR_INTERRUPT, 0),
        ] {
            interrupts.set_priority(interrupt, HIGHEST_PRIORITY);
            interrupts.set_group(interrupt, 0);
            interrupts.set_enable(interrupt, true);
            interrupts.set_target_cores(interrupt, core_mask);
            interrupts.set_mode(interrupt, InterruptMode::Level);
        }
    }

    /// Returns true if this is the first core that runs after a sleep.
    #[doc(alias = "IsExitLp0")]
    pub fn is_exit_from_sleep(memory_controller: &impl Registers<mc::Mc>) -> bool {
        memory_controller.read(mc::SECURITY_CFG3) == 0
    }

    /// Finishes the start of a core that was off.
    ///
    /// # Panics
    ///
    /// Panics if the monitor did not turn the core on.
    #[doc(alias = "SetupSocSecurityWarmboot")]
    #[doc(alias = "ValidateResetExpected")]
    pub fn setup_after_reset(&mut self) {
        let core = self.platform.current_core();
        if !core::mem::take(&mut self.cores[core].is_reset_expected) {
            self.fail(ErrorInfo::UNEXPECTED_RESET, "unexpected reset");
        }

        if Self::is_exit_from_sleep(&self.devices.memory_controller) {
            self.setup_log(b"OHAYO\n");
            self.setup_engine_and_interrupts();
            self.devices.engine.generate_srk();
            self.setup_soc_security();
            self.setup_pmc_and_mc_secure();
            self.setup_after_sleep();
            self.setup_soc_protections();
        }
        self.setup_core();
    }

    #[doc(alias = "SetupForLp0Exit")]
    fn setup_after_sleep(&mut self) {
        let secmon = &self.context.secmon;
        let target = secmon.target_firmware();
        let is_icosa = secmon.hardware_type() == HardwareType::Icosa;
        // Older systems do not ask for it, but need it too.
        let is_forced =
            target < TargetFirmware::V4_0_0 || (target < TargetFirmware::V8_0_0 && is_icosa);
        if is_forced || self.is_charger_high_impedance_enabled {
            self.devices.pins.setup_i2c1();
            self.devices.clocks.enable(Device::I2c1);
            self.devices.i2c1.initialize();
            self.devices.charger().set_high_impedance(false);
            self.devices.clocks.disable(Device::I2c1);
        }

        self.random.fill(&mut self.devices.engine);
        // The call that started the sleep has never released it.
        self.is_engine_locked = false;
    }

    /// Turns the protections on that the boot loader could not work with.
    #[doc(alias = "SetupSocProtections")]
    pub fn setup_soc_protections(&mut self) {
        self.setup_gpu_carveout();
        self.setup_kernel_carveouts();
        self.disable_arc();
        self.disable_untranslated_access();

        // The oldest kernel does not work with the rest.
        if self.target_firmware() <= TargetFirmware::V1_0_0 {
            return;
        }
        self.save_warmboot_carveout();
        self.devices.power.lock(SecureRegister::CARVEOUT);

        self.set_bpmp_vectors([BPMP_EXCEPTION_VECTOR; BPMP_VECTOR_COUNT]);
        self.devices.bus.modify(
            ahb::ARBITRATION_DISABLE,
            ahb::ARBITRATION_DISABLE_COP.value(InvertedSwitch::Disable),
        );
        self.enable_bpmp_smmu();

        let flow_registers = self.devices.flow.registers();
        let stopped = flow::HALT_COP_EVENTS_MODE.value(HaltCopEventsMode::FlowModeStop);
        while !flow_registers.has(flow::HALT_COP_EVENTS, stopped) {
            self.devices.timer.wait_us(1);
        }

        self.devices.clocks.enable(Device::ActivityMonitor);
        if !self.platform.is_jtag_enabled() {
            flow_registers.write_fields(
                flow::HALT_COP_EVENTS,
                stopped | flow::HALT_COP_EVENTS_JTAG.value(State::Disabled),
            );
            self.devices.activity.start();
        }
    }

    pub(crate) fn set_bpmp_vectors(&self, vectors: [u32; BPMP_VECTOR_COUNT]) {
        for (index, vector) in vectors.into_iter().enumerate() {
            self.devices
                .vectors
                .write(evp::COP_RESET_VECTOR.add(index * 4), vector);
        }
    }

    /// Sets the devices up that each core has for itself.
    #[doc(alias = "SetupCpuCoreContext")]
    pub fn setup_core(&mut self) {
        let core = self.platform.current_core();
        self.devices.flow.reset_core(core);
        let interrupts = &self.devices.interrupts;
        interrupts.initialize_core();
        interrupts.set_priority(FIQ_INTERRUPT, HIGHEST_PRIORITY);
        interrupts.set_group(FIQ_INTERRUPT, 0);
        interrupts.set_enable(FIQ_INTERRUPT, true);

        if let Some(registers) = self.cores[core].debug_registers.take() {
            self.platform.set_debug_registers(&registers);
        }
    }

    /// Returns the frequency of the system counter in Hz.
    pub fn counter_frequency(&self) -> u32 {
        self.devices.system_counter.read(sysctr0::CNTFID0)
    }

    /// Returns true if errors on the bus are for the normal world to handle.
    #[doc(alias = "SetupCpuSErrorDebug")]
    pub fn is_serror_debug_enabled(&self) -> bool {
        let data = &self.context.boot_config.data;
        data.is_development_function_enabled() && data.is_serror_debug_enabled()
    }
}

const _: () = {
    assert!(evp::COP_FIQ_VECTOR.offset() == evp::COP_RESET_VECTOR.offset() + 7 * 4);
    assert!(CORE_COUNT == 4);
    assert!(page_table::PAGE_SIZE == 0x1000);
};

#[cfg(test)]
mod tests {
    use ams_exo_boot::ConfigurationFlags;

    use super::*;
    use crate::testing::{Setup, saved_events};

    #[test]
    fn mariko_has_more_locks() {
        let erista = expected_sticky_bits(SocType::Erista);
        assert_eq!(erista.se_security, 1);
        assert_eq!(erista.crypto_security_perkey, 0x3F);
        assert_eq!(erista.crypto_keytable_access[5..9], [0x6A, 0, 0, 0x2A]);
        let mariko = expected_sticky_bits(SocType::Mariko);
        assert_eq!(mariko.se_security, 0x21);
        assert_eq!(mariko.crypto_keytable_access[9..13], [0x2A, 0x80, 0, 0x80]);
    }

    #[test]
    fn takes_the_configuration_over() {
        let mut setup = Setup::erista();
        let mut storage = SecureMonitorStorageConfiguration::new(TargetFirmware::V5_0_0);
        storage.flags = ConfigurationFlags::FORCE_ENABLE_USB30;
        setup.monitor.setup_first(&storage);
        assert_eq!(setup.monitor.target_firmware(), TargetFirmware::V5_0_0);
        let flags = setup.monitor.context.secmon.flags;
        assert_eq!(flags, ConfigurationFlags::FORCE_ENABLE_USB30);

        storage.magic = *b"EXO1";
        setup.monitor.setup_first(&storage);
        assert_eq!(setup.monitor.target_firmware(), TargetFirmware::CURRENT);
        let flags = setup.monitor.context.secmon.flags;
        assert_eq!(flags, ConfigurationFlags::DEFAULT);
    }

    #[test]
    fn locks_the_reset_vector_after_it_is_set() {
        let setup = Setup::erista();
        setup.bus.take();
        setup.monitor.setup_reset_vector();
        let writes = saved_events(&setup.bus);
        let expected = [
            ("evp", 0x100, 0),
            ("sb", 0x230, 0x7C01_2801),
            ("sb", 0x234, 0),
            ("sb", 0x200, 2),
            ("pmc", 0x368, 0x7C01_2800),
            ("pmc", 0x36C, 0),
        ];
        assert_eq!(writes[..6], expected);
        assert!(writes[6..].iter().all(|write| write.0 == "pmc"));
        assert_eq!(writes.len(), 7);
    }

    #[test]
    fn stops_the_boot_processor() {
        let mut setup = Setup::erista();
        setup.flow.preset(flow::HALT_COP_EVENTS, 2 << 29);
        setup.monitor.setup_soc_protections();
        assert_eq!(setup.vectors.peek(evp::COP_RESET_VECTOR), 0x7D00_0000);
        assert_eq!(setup.vectors.peek(evp::COP_FIQ_VECTOR), 0x7D00_0000);
        assert_eq!(setup.flow.peek(flow::HALT_COP_EVENTS), 2 << 29);
        assert_eq!(setup.pmc.peek(pmc::SECURE_SCRATCH39), 0x88);
        assert_eq!(setup.pmc.peek(pmc::SECURE_SCRATCH51), 0x4000);
        assert_eq!(setup.pmc.peek(pmc::SECURE_SCRATCH55), 1 << 12);
        assert_eq!(setup.pmc.peek(pmc::SECURE_SCRATCH74), 1 << 15 | 1 << 30);
    }

    #[test]
    #[should_panic(expected = "unexpected reset")]
    fn cores_do_not_start_on_their_own() {
        let mut setup = Setup::erista();
        setup.monitor.setup_after_reset();
    }
}
