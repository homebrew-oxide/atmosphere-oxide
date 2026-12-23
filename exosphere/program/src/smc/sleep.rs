// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The way into the sleep of the console, in which only DRAM and a part of the
//! power management controller keep their content.

use ams_common::TargetFirmware;
use ams_exo_boot::key_slots;
use ams_exo_boot::layout::{
    PHYSICAL_DRAM_SECURE_DATA_STORE_SECURITY_ENGINE_STATE, PHYSICAL_IRAM_SC7_FIRMWARE,
};
use ams_exo_se::{AesBlock, Context, KeySize, Output};
use ams_exo_soc::clkrst::Device;
use ams_exo_soc::fuse::SocType;
use ams_exo_soc::gpio::Port;
use ams_exo_soc::pmc::{LockState, SecureRegister};
use ams_exo_soc::pmic::Pmic;
use ams_reg::{Register, Registers};
use ams_tegra::clkrst::{self, Device as ClockDevice};
use ams_tegra::flow_ctlr::{self, CpunCsrEnableExt, HaltCopEventsMode};
use ams_tegra::pmc::{self, Pmc};
use ams_tegra::{InvertedSwitch, State, Switch, ahb_arbc, apb_misc};
use ams_util::Timer;

use super::{Arguments, CallError};
use crate::cpu::EntryContext;
use crate::platform::Platform;
use crate::{Exit, Monitor};

/// Memory that keeps the state of the monitor while the console sleeps, or that
/// helps to get it there.
pub trait SleepMemory {
    /// Returns where the boot ROM looks for the state of the security engine.
    fn engine_context(&mut self) -> &mut Context;

    /// Returns the secure memory without its volatile part, and work memory of
    /// the same size. The first one contains the monitor, so the caller must
    /// not change any state of it while it uses the memory.
    fn secure_memory(&mut self) -> (&[u8], &mut [u8]);

    /// Copies the work memory to DRAM.
    fn store_work_memory(&mut self);

    /// Copies the debug code of the monitor to DRAM.
    fn store_debug_code(&mut self);

    /// Loads the firmware that the boot processor runs last. Returns what is
    /// in its memory after that.
    fn load_sleep_firmware(&mut self, firmware: &[u8]) -> &[u8];
}

/// The type of a sleep in the first argument.
const POWER_DOWN: u32 = 1 << 16;
#[doc(alias = "PowerStateId_Sc7")]
const SC7: u32 = 27;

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

impl<P: Platform> Monitor<P> {
    /// Prepares the console for a sleep. All other cores are off already.
    #[doc(alias = "SmcSuspendCpu")]
    #[doc(alias = "SuspendCpuImpl")]
    pub(super) fn suspend(&mut self, arguments: &Arguments) -> Result<Exit, CallError> {
        self.lock_engine()?;
        let [_, state, address, argument, ..] = arguments.0;
        let state = state as u32;
        let is_supported = state & POWER_DOWN != 0 && state & 0xFFFF == SC7;
        if !is_supported {
            self.is_engine_locked = false;
            return Err(CallError::PsciDenied);
        }

        if self.is_charger_high_impedance_enabled {
            self.start_charger_high_impedance();
        }
        let devices = &self.devices;
        devices.power.enable_wake_event_detection(&devices.timer);
        devices.clocks.enable(Device::I2c5);
        devices.i2c5.initialize();
        Pmic::new(&devices.i2c5).enable_sleep();
        if self.target_firmware() >= TargetFirmware::V2_0_0 {
            self.check_state_before_sleep();
        }

        let core = self.platform.current_core();
        self.devices.power.configure_for_sleep();
        let flow = &self.devices.flow;
        flow.set_cc4_control(core, 0);
        flow.halt_core(core, false);
        flow.clear_l2_flush_control();
        flow.set_power_gating(core, CpunCsrEnableExt::PowergateCpuTurnoffCpurail);

        self.set_entry_context(core, EntryContext { argument, address });
        self.mark_core_off();
        // The engine stays locked until the console is awake.
        Ok(Exit::Suspend)
    }

    /// Stops the charger from taking power.
    fn start_charger_high_impedance(&self) {
        const TIMEOUT_US: u32 = 50_000;
        let devices = &self.devices;
        devices.clocks.enable(Device::I2c1);
        let charger = devices.charger();
        if !charger.is_high_impedance() {
            charger.set_high_impedance(true);
            // Its interrupt is at the pin Z0.
            let start = devices.timer.now_us();
            while devices.timer.now_us().wrapping_sub(start) <= TIMEOUT_US {
                if devices.pins.gpio().read(Port::Z.input()) & 1 == 0 {
                    // The charger needs a bit longer than it says.
                    devices.timer.wait_us(256);
                    break;
                }
            }
        }
        devices.clocks.disable(Device::I2c1);
    }

    /// # Panics
    ///
    /// Panics if a device could change memory during the sleep.
    #[doc(alias = "ValidateSocStateForSuspend")]
    fn check_state_before_sleep(&self) {
        let power = self.devices.power.registers();
        let other_cores = pmc::PWRGATE_STATUS_CE123.value(0);
        assert!(
            power.has(pmc::PWRGATE_STATUS, other_cores),
            "another core is on"
        );
        let jtag = match self.platform.is_jtag_enabled() {
            true => State::Enabled,
            false => State::Disabled,
        };
        let halted = flow_ctlr::HALT_COP_EVENTS_MODE.value(HaltCopEventsMode::FlowModeStop)
            | flow_ctlr::HALT_COP_EVENTS_JTAG.value(jtag);
        let events = self
            .devices
            .flow
            .registers()
            .read(flow_ctlr::HALT_COP_EVENTS);
        assert!(events == halted.bits(), "the boot processor is running");

        // Older systems do not do the rest.
        if self.target_firmware() < TargetFirmware::V6_0_0 {
            return;
        }
        let clocks = self.devices.clocks.registers();
        for device in [
            ClockDevice::USB2,
            ClockDevice::APBDMA,
            ClockDevice::AHBDMA,
            ClockDevice::USBD,
        ] {
            let is_in_reset = clocks.has(device.bank().reset(), device.value(Switch::Enable));
            assert!(is_in_reset, "a device is not in reset");
        }
        let blocked = ahb_arbc::ARBITRATION_DISABLE_COP.value(InvertedSwitch::Disable)
            | ahb_arbc::ARBITRATION_DISABLE_AHBDMA.value(InvertedSwitch::Disable)
            | ahb_arbc::ARBITRATION_DISABLE_USB.value(InvertedSwitch::Disable)
            | ahb_arbc::ARBITRATION_DISABLE_USB2.value(InvertedSwitch::Disable);
        assert!(
            self.devices.bus.has(ahb_arbc::ARBITRATION_DISABLE, blocked),
            "a device can use the bus"
        );
        for device in [
            ClockDevice::GPIO,
            ClockDevice::FUSE,
            ClockDevice::KFUSE,
            ClockDevice::IRAMA,
            ClockDevice::IRAMB,
            ClockDevice::IRAMC,
            ClockDevice::IRAMD,
            ClockDevice::ACTMON,
            ClockDevice::ENTROPY,
        ] {
            let has_clock = clocks.has(device.bank().clock(), device.value(Switch::Enable));
            assert!(has_clock, "a device has no clock");
        }
    }

    /// Stores the state of the monitor and starts the firmware that turns DRAM
    /// to its sleep mode. The core must wait for an interrupt after this.
    ///
    /// # Panics
    ///
    /// Panics if the secrets for the wake up are not safe.
    #[doc(alias = "SaveSecureContextAndSuspend")]
    pub fn enter_sleep(&mut self, memory: &mut impl SleepMemory) {
        let is_mariko = self.context.secmon.soc_type() == SocType::Mariko;
        if is_mariko {
            self.save_state_mariko();
        } else {
            self.save_state_erista(memory);
        }
        memory.store_debug_code();
        if self.target_firmware() >= TargetFirmware::V2_0_0 {
            self.start_sleep_firmware(memory);
        }
        self.setup_log(b"OYASUMI\n");
        if !is_mariko {
            // The boot ROM has a check of the warm boot firmware that only
            // Nintendo's own can pass. This turns it off.
            let registers = self.devices.power.registers();
            registers.write(pmc::SCRATCH31, 0x2202_E012);
            registers.write(pmc::SCRATCH32, 0x6001_DC28);
        }
    }

    /// Mariko has memory for the state that no program can reach.
    #[doc(alias = "SaveSecureContextForMariko")]
    fn save_state_mariko(&mut self) {
        self.devices.engine.save_context_automatic();
        self.devices.engine.save_tzram_automatic();
    }

    /// Encrypts the state with a new key, which only the warm boot firmware can
    /// get back.
    #[doc(alias = "SaveSecureContextForErista")]
    fn save_state_erista(&mut self, memory: &mut impl SleepMemory) {
        let mut key_source: AesBlock = [0; 16];
        self.devices.engine.random_bytes(&mut key_source);
        self.hide_block(
            &KEY_SOURCE,
            &key_source,
            SecureRegister::KEY_SOURCE_WRITE,
            SecureRegister::KEY_SOURCE_READ,
        );

        let engine = &mut self.devices.engine;
        engine.set_random_key(key_slots::TZRAM_SAVE_KEK);
        engine.validate_error_status();
        engine.set_secure(false);
        engine.save_context(memory.engine_context());
        let context = PHYSICAL_DRAM_SECURE_DATA_STORE_SECURITY_ENGINE_STATE.start();
        let power = self.devices.power.registers();
        power.write(pmc::SCRATCH43, context as u32);
        engine.set_secure(true);
        engine.validate_error_status();

        engine.clear_aes_key_slot(key_slots::TZRAM_SAVE_KEY);
        engine.set_encrypted_aes_key(
            key_slots::TZRAM_SAVE_KEY,
            key_slots::TZRAM_SAVE_KEK,
            KeySize::Bits256,
            &key_source,
        );
        let (input, output) = memory.secure_memory();
        let data = Output::To { output, input };
        engine.encrypt_aes_cbc(key_slots::TZRAM_SAVE_KEY, KeySize::Bits256, data, &[0; 16]);
        let mac = engine.aes_cmac(key_slots::TZRAM_SAVE_KEY, KeySize::Bits256, input);
        memory.store_work_memory();
        self.hide_block(
            &CMAC,
            &mac,
            SecureRegister::CMAC_WRITE,
            SecureRegister::CMAC_READ,
        );
    }

    /// Stores a block where only the boot processor can get it after the wake
    /// up.
    ///
    /// # Panics
    ///
    /// Panics if somebody else has locked or changed the registers.
    fn hide_block(
        &self,
        registers: &[Register<Pmc>; 4],
        block: &AesBlock,
        write: SecureRegister,
        read: SecureRegister,
    ) {
        let power = &self.devices.power;
        let is_locked = |groups| power.lock_state(groups) == LockState::Locked;
        let words = || {
            let words = block.as_chunks().0.iter();
            registers
                .iter()
                .zip(words.map(|word| u32::from_le_bytes(*word)))
        };
        assert!(!is_locked(write | read), "registers are locked");
        for (register, word) in words() {
            power.registers().write(*register, word);
        }
        power.lock(write);
        assert!(is_locked(write), "registers are not locked");
        for (register, word) in words() {
            let stored = power.registers().read(*register);
            assert!(stored == word, "registers have changed");
        }
        power.lock(read);
        assert!(is_locked(write | read), "registers are not locked");
    }

    #[doc(alias = "LoadAndStartSc7BpmpFirmware")]
    fn start_sleep_firmware(&mut self, memory: &mut impl SleepMemory) {
        let firmware = self.programs.sleep;
        assert!(!firmware.is_empty(), "this build has no sleep firmware");
        let clocks = self.devices.clocks.registers();
        clocks.write_fields(
            clkrst::RST_DEV_L_SET,
            clkrst::RST_DEV_L_SET_SET_COP_RST.value(Switch::Enable),
        );
        // The firmware needs the power management controller.
        self.devices.apb_misc.modify(
            apb_misc::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG0_0,
            apb_misc::SECURE_REGS_APB_SLAVE_SECURITY_ENABLE_REG0_PMC_SECURITY_EN
                .value(Switch::Disable),
        );

        let reset_vector = PHYSICAL_IRAM_SC7_FIRMWARE.start() as u32;
        let mut vectors = [reset_vector + 4; 8];
        vectors[0] = reset_vector;
        self.set_bpmp_vectors(vectors);
        self.devices.activity.stop();
        assert!(
            memory.load_sleep_firmware(firmware) == firmware,
            "sleep firmware is damaged"
        );

        clocks.write_fields(
            clkrst::RST_DEV_L_CLR,
            clkrst::RST_DEV_L_CLR_CLR_COP_RST.value(Switch::Enable),
        );
        self.devices.flow.registers().write_fields(
            flow_ctlr::HALT_COP_EVENTS,
            flow_ctlr::HALT_COP_EVENTS_MODE.value(HaltCopEventsMode::FlowModeNone),
        );
    }
}

#[cfg(test)]
mod tests {
    use ams_crypto::{Aes256, CbcDecryptor, Cmac};
    use ams_exo_soc::fuse::HardwareType;
    use bytemuck::Zeroable;

    use super::*;
    use crate::testing::{Setup, saved_events};

    struct TestMemory {
        context: Box<Context>,
        secure: Vec<u8>,
        work: Vec<u8>,
        stored: Vec<u8>,
        has_debug_code: bool,
        firmware: Vec<u8>,
        is_damaged: bool,
    }

    impl TestMemory {
        fn new() -> Self {
            Self {
                context: Box::new(Context::zeroed()),
                secure: (0..0x100).map(|index| index as u8).collect(),
                work: vec![0; 0x100],
                stored: Vec::new(),
                has_debug_code: false,
                firmware: Vec::new(),
                is_damaged: false,
            }
        }
    }

    impl SleepMemory for TestMemory {
        fn engine_context(&mut self) -> &mut Context {
            &mut self.context
        }

        fn secure_memory(&mut self) -> (&[u8], &mut [u8]) {
            (&self.secure, &mut self.work)
        }

        fn store_work_memory(&mut self) {
            self.stored = self.work.clone();
        }

        fn store_debug_code(&mut self) {
            self.has_debug_code = true;
        }

        fn load_sleep_firmware(&mut self, firmware: &[u8]) -> &[u8] {
            self.firmware = firmware.to_vec();
            self.firmware[0] ^= self.is_damaged as u8;
            &self.firmware
        }
    }

    /// Gives the devices the state that the system must leave them in.
    fn prepare_devices(setup: &Setup) {
        setup.make_bootable();
        let devices = &setup.monitor.devices;
        let clocks = devices.clocks.registers();
        for device in [
            ClockDevice::USB2,
            ClockDevice::APBDMA,
            ClockDevice::AHBDMA,
            ClockDevice::USBD,
        ] {
            clocks.modify(device.bank().reset(), device.value(Switch::Enable));
        }
        for device in [
            ClockDevice::GPIO,
            ClockDevice::FUSE,
            ClockDevice::KFUSE,
            ClockDevice::IRAMA,
            ClockDevice::IRAMB,
            ClockDevice::IRAMC,
            ClockDevice::IRAMD,
            ClockDevice::ACTMON,
            ClockDevice::ENTROPY,
        ] {
            clocks.modify(device.bank().clock(), device.value(Switch::Enable));
        }
        devices.bus.preset(ahb_arbc::ARBITRATION_DISABLE, u32::MAX);
        saved_events(&setup.bus);
    }

    fn suspend(setup: &mut Setup, state: u64) -> (Option<Exit>, u64) {
        let mut arguments = Arguments([0xC400_0001, state, 0x8006_0000, 0x55, 0, 0, 0, 0]);
        let exit = setup.monitor.handle_call(1, &mut arguments);
        (exit, arguments.0[0])
    }

    #[test]
    fn prepares_the_last_core() {
        let mut setup = Setup::erista();
        prepare_devices(&setup);
        assert_eq!(suspend(&mut setup, 0x1_001B), (Some(Exit::Suspend), 0));
        assert_eq!(setup.flow.peek(flow_ctlr::CPU0_CSR), 0xC101 | 2 << 12);
        assert_eq!(setup.flow.peek(flow_ctlr::HALT_CPU0_EVENTS), 2 << 29);
        assert_eq!(setup.flow.peek(flow_ctlr::CC4_CORE0_CTRL), 0);
        assert!(setup.monitor.is_engine_locked);
        assert!(!setup.monitor.cores[0].is_on);
        let entry = setup.monitor.take_entry_context();
        assert_eq!((entry.address, entry.argument), (0x8006_0000, 0x55));
    }

    #[test]
    fn knows_only_one_type_of_sleep() {
        let mut setup = Setup::erista();
        for state in [0, 27, 0x1_0000, 0x1_001C, 0x1_011B] {
            assert_eq!(suspend(&mut setup, state), (None, 0xFFFF_FFFD));
            assert!(!setup.monitor.is_engine_locked);
        }
    }

    #[test]
    #[should_panic(expected = "a device is not in reset")]
    fn no_device_may_change_memory() {
        let mut setup = Setup::erista();
        setup.make_bootable();
        suspend(&mut setup, 0x1_001B);
    }

    #[test]
    #[should_panic(expected = "the boot processor is running")]
    fn the_boot_processor_must_be_halted() {
        suspend(&mut Setup::erista(), 0x1_001B);
    }

    #[test]
    fn hides_the_state_on_erista() {
        let mut setup = Setup::erista();
        let mut memory = TestMemory::new();
        setup.monitor.enter_sleep(&mut memory);

        let block = |registers: &[Register<Pmc>; 4]| -> [u8; 16] {
            let words = registers.map(|register| setup.pmc.peek(register).to_le_bytes());
            words.concat().try_into().unwrap()
        };
        let slot = key_slots::TZRAM_SAVE_KEY.index();
        let key: [u8; 32] = setup.engine.aes_slot(slot).key;
        assert_ne!(block(&KEY_SOURCE), [0; 16]);
        assert_eq!(block(&CMAC), Cmac::mac(Aes256::new(&key), &memory.secure));
        let mut data = memory.stored;
        let mut cbc = CbcDecryptor::new(Aes256::new(&key), &[0; 16]);
        cbc.decrypt_blocks(data.as_chunks_mut().0);
        assert_eq!(data, memory.secure);

        let power = &setup.monitor.devices.power;
        for group in [
            SecureRegister::KEY_SOURCE_WRITE,
            SecureRegister::KEY_SOURCE_READ,
            SecureRegister::CMAC_WRITE,
            SecureRegister::CMAC_READ,
        ] {
            assert_eq!(power.lock_state(group), LockState::Locked);
        }
        assert_ne!(setup.pmc.peek(pmc::SCRATCH43), 0);
        assert_eq!(setup.pmc.peek(pmc::SCRATCH31), 0x2202_E012);
        assert_eq!(setup.pmc.peek(pmc::SCRATCH32), 0x6001_DC28);
    }

    #[test]
    fn starts_the_firmware_of_the_boot_processor() {
        let mut setup = Setup::new(HardwareType::Iowa, TargetFirmware::CURRENT);
        let mut memory = TestMemory::new();
        let engine = &mut setup.monitor.devices.engine;
        engine.configure_automatic_context_save();
        saved_events(&setup.bus);
        setup.monitor.enter_sleep(&mut memory);
        assert!(memory.has_debug_code && memory.stored.is_empty());
        assert_eq!(memory.firmware, b"sleep firmware");
        assert_eq!(setup.pmc.peek(pmc::SCRATCH31), 0);
        let writes = saved_events(&setup.bus);
        let mut vectors: Vec<u32> = writes
            .iter()
            .filter(|write| write.0 == "evp")
            .map(|write| write.2)
            .collect();
        vectors.sort_unstable();
        assert_eq!(vectors[0], 0x4000_3000);
        assert_eq!(vectors[1..], [0x4000_3004; 7]);
        let resets: Vec<_> = writes
            .iter()
            .filter(|write| write.0 == "clkrst" || write.0 == "flow")
            .collect();
        let expected = [
            &("clkrst", 0x300, 2),
            &("clkrst", 0x304, 2),
            &("flow", 4, 0),
        ];
        assert_eq!(resets[..3], expected);
    }

    #[test]
    fn the_first_system_starts_the_firmware_itself() {
        let mut setup = Setup::new(HardwareType::Icosa, TargetFirmware::V1_0_0);
        let mut memory = TestMemory::new();
        setup.monitor.enter_sleep(&mut memory);
        assert!(memory.firmware.is_empty() && memory.has_debug_code);
    }

    #[test]
    #[should_panic(expected = "sleep firmware is damaged")]
    fn checks_the_firmware() {
        let mut memory = TestMemory::new();
        memory.is_damaged = true;
        Setup::erista().monitor.enter_sleep(&mut memory);
    }

    #[test]
    #[should_panic(expected = "registers are locked")]
    fn nobody_else_may_lock_the_registers() {
        let mut setup = Setup::erista();
        let power = &setup.monitor.devices.power;
        power.lock(SecureRegister::KEY_SOURCE_WRITE | SecureRegister::KEY_SOURCE_READ);
        setup.monitor.enter_sleep(&mut TestMemory::new());
    }
}
