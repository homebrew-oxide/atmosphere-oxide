// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The boot of the monitor, next to the boot loader on the boot processor.

mod keys;
mod pss;

use ams_common::TargetFirmware;
use ams_crypto::constant_time_eq;
use ams_exo_boot::layout::{
    DRAM_PACKAGE2_PAYLOADS, PHYSICAL_DRAM_SECURE_DATA_STORE_WARMBOOT_FIRMWARE,
};
use ams_exo_boot::{
    BootConfig, BootloaderAttributes, BootloaderState, ErrorInfo, Package2Header, Package2Meta,
    SecureMonitorParameters, VolatileKeys, key_generation, key_slots,
};
use ams_exo_se::{AesBlock, KeySize, Output, Sha256Hash};
use ams_exo_soc::fuse::SocType;
use ams_reg::{Field, Registers};
use ams_tegra::{Switch, pmc, sysctr0};
use ams_util::Timer;
use bytemuck::Zeroable;

use self::pss::verify_signature;
use crate::Monitor;
use crate::cpu::EntryContext;
use crate::platform::Platform;

/// The kernel gets a counter without its highest bits, so that the counter
/// cannot overflow.
const COUNTER_MASK: u64 = (1 << 55) - 1;

/// The memory that the monitor uses only during the boot.
pub trait BootMemory {
    fn keys(&self) -> &VolatileKeys;

    /// Returns what the boot loader has left before it started the monitor.
    fn parameters(&self) -> SecureMonitorParameters;

    fn bootloader_state(&self) -> BootloaderState;

    /// Tells the boot loader that the security engine is ready.
    fn set_initialized(&mut self);

    #[doc(alias = "ClearIramBootCode")]
    fn clear_boot_code(&mut self);

    /// Reads the boot configuration, which the boot loader has loaded.
    fn read_boot_config(&self, config: &mut BootConfig);

    /// Moves the warm boot firmware to where only the monitor has access.
    fn store_warmboot_firmware(&mut self);

    /// Moves the program that shows fatal errors to the TZRAM that only Mariko
    /// has. Other consoles lose the mapping of it.
    #[doc(alias = "LoadMarikoProgram")]
    fn load_fatal_program(&mut self, soc_type: SocType);

    /// Writes to the end of the carveout of the GPU. `distance` is how far
    /// before the end the words start.
    fn write_gpu_carveout(&mut self, distance: usize, words: &[u32]);

    /// Returns package 2 with its header. It has at least `size` bytes.
    fn package2(&self, size: usize) -> &[u8];

    /// Returns a part of package 2 and the memory where the kernel expects it.
    /// `offset` counts from the load address.
    ///
    /// # Panics
    ///
    /// Panics if the memory is not available for package 2.
    fn package2_payload(&mut self, source: usize, offset: u32, size: usize) -> (&mut [u8], &[u8]);

    /// Makes all cores see the kernel. Then clears the keys and removes all
    /// memory from the address space that the monitor has no use for later.
    #[doc(alias = "ClearIramBootKeys")]
    #[doc(alias = "UnmapPhysicalIdentityMapping")]
    #[doc(alias = "UnmapDram")]
    fn finish(&mut self);
}

impl<P: Platform> Monitor<P> {
    /// Does all of the boot after [`setup_first`](Self::setup_first).
    ///
    /// # Panics
    ///
    /// Panics if the console is not in the expected state, or if package 2 is
    /// not valid.
    #[doc(alias = "Main")]
    pub fn boot(&mut self, memory: &mut impl BootMemory) {
        self.save_boot_info(memory);
        self.initialize_cold_boot(memory.keys());
        self.setup_soc_security();
        self.setup_core();
        memory.clear_boot_code();
        memory.set_initialized();

        self.wait_for_bootloader(memory, BootloaderState::LOADED_BOOT_CONFIG);
        self.load_boot_config(memory);
        let counter = self.context.boot_config.data.initial_tsc_value() & COUNTER_MASK;
        self.enable_system_counter(counter);

        self.wait_for_bootloader(memory, BootloaderState::INITIALIZED_DRAM);
        self.setup_pmc_and_mc_secure();
        memory.store_warmboot_firmware();
        memory.load_fatal_program(self.context.secmon.soc_type());
        self.write_gpu_carveout(memory);

        self.wait_for_bootloader(memory, BootloaderState::LOADED_PACKAGE2);
        let entrypoint = self.load_package2(memory);
        self.set_entry_context(
            0,
            EntryContext {
                address: DRAM_PACKAGE2_PAYLOADS.start() + u64::from(entrypoint),
                argument: 0,
            },
        );
        memory.finish();

        self.wait_for_bootloader(memory, BootloaderState::DONE);
        self.setup_soc_protections();
        self.has_legacy_import_calls = self.target_firmware() < TargetFirmware::V5_0_0;
    }

    #[doc(alias = "WaitForNxBootloader")]
    fn wait_for_bootloader(&self, memory: &impl BootMemory, state: BootloaderState) {
        while memory.bootloader_state() < state {
            self.devices.timer.wait_us(1);
        }
    }

    // Like `load_package2`, this needs too much of the stack to be inline.
    #[doc(alias = "SaveBootInfo")]
    #[inline(never)]
    fn save_boot_info(&mut self, memory: &impl BootMemory) {
        let parameters = memory.parameters();
        self.bct = parameters.bct_params;
        self.deprecated_boot_reason = u32::from(parameters.deprecated_boot_reason_state) << 24
            | parameters.deprecated_boot_reason_value & 0xFF_FFFF;
    }

    #[doc(alias = "IsRecoveryBoot")]
    pub(crate) fn is_recovery_boot(&self) -> bool {
        let attributes = self.bct.bootloader_attributes;
        attributes.contains(BootloaderAttributes::RECOVERY_BOOT)
    }

    #[doc(alias = "InitializeColdBoot")]
    fn initialize_cold_boot(&mut self, keys: &VolatileKeys) {
        self.validate_system_counter();
        let engine = &mut self.devices.engine;
        engine.set_tzram_secure();
        engine.set_per_key_secure();
        engine.set_context_save_secure();
        self.setup_power_registers();
        self.devices.engine.generate_srk();
        self.initialize_keys(keys);
        self.save_key_slot_test_vector();
    }

    #[doc(alias = "ValidateSystemCounters")]
    fn validate_system_counter(&self) {
        let registers = &self.devices.system_counter;
        assert!(
            registers.read(sysctr0::CNTFID0) == 19_200_000,
            "wrong frequency of the system counter"
        );
        let ids = [
            sysctr0::COUNTERID4,
            sysctr0::COUNTERID0,
            sysctr0::COUNTERID8,
        ];
        let mut ids = ids
            .into_iter()
            .flat_map(|first| (0..4).map(move |index| first.add(index * 4)));
        assert!(
            ids.all(|id| registers.read(id) == 0),
            "wrong system counter"
        );
    }

    /// Tells the boot ROM what to do when the console wakes. The boot loader has
    /// stored the key of the warm boot firmware already.
    #[doc(alias = "SetupPmcRegisters")]
    fn setup_power_registers(&self) {
        let registers = self.devices.power.registers();
        let firmware = PHYSICAL_DRAM_SECURE_DATA_STORE_WARMBOOT_FIRMWARE.start() as u32;
        let address = match self.context.secmon.soc_type() {
            SocType::Mariko => pmc::SECURE_SCRATCH119,
            _ => pmc::SCRATCH1,
        };
        registers.write(address, firmware);

        // This turns the log of the boot ROM on.
        const LOG_MODE: Field<pmc::Pmc> = Field::new(18, 2);
        registers.modify(pmc::SCRATCH20, LOG_MODE.value(0));
        const WATCHDOG_RESET: Field<pmc::Pmc> = Field::new(0, 1);
        registers.modify(pmc::SCRATCH190, WATCHDOG_RESET.value(0));
        const HIDE_PRIVATE_KEY: Field<pmc::Pmc> = Field::new(4, 1);
        registers.modify(pmc::SECURE_SCRATCH21, HIDE_PRIVATE_KEY.value(1));
    }

    /// Takes the boot configuration over on development consoles. Without a
    /// signature for this console, only its unsigned part counts.
    #[doc(alias = "LoadBootConfig")]
    #[doc(alias = "VerifyOrClearBootConfig")]
    #[doc(alias = "VerifyBootConfigSignature")]
    #[doc(alias = "VerifyBootConfigEcid")]
    fn load_boot_config(&mut self, memory: &impl BootMemory) {
        if self.context.secmon.is_production() {
            self.context.boot_config = Zeroable::zeroed();
            return;
        }
        let config = &mut self.context.boot_config;
        memory.read_boot_config(config);
        let ecid = self.devices.fuses.ecid();
        let is_valid =
            verify_signature(
                &mut self.devices.engine,
                &memory.keys().boot_config_rsa_modulus,
                &mut config.signature,
                bytemuck::bytes_of(&config.signed_data),
            ) && constant_time_eq(bytemuck::cast_slice(&ecid.0), &config.signed_data.ecid);
        if !is_valid {
            config.signed_data = Zeroable::zeroed();
        }
    }

    #[doc(alias = "EnableTsc")]
    fn enable_system_counter(&self, value: u64) {
        let registers = &self.devices.system_counter;
        registers.write(sysctr0::CNTCV0, value as u32);
        registers.write(sysctr0::CNTCV1, (value >> 32) as u32);
        registers.write_fields(
            sysctr0::CNTCR,
            sysctr0::CNTCR_HDBG.value(Switch::Enable) | sysctr0::CNTCR_EN.value(Switch::Enable),
        );
    }

    /// Writes what the firmware of the GPU and of the TSEC expect.
    #[doc(alias = "WriteGpuCarveoutMagicNumbers")]
    fn write_gpu_carveout(&self, memory: &mut impl BootMemory) {
        const GPU_MAGIC: u32 = 0xC0ED_BBCC;
        const SKU_INFO: u32 = 0x83;
        const HDCP_MICROCODE_VERSION: u32 = 2;
        let chip_id = match self.context.secmon.soc_type() {
            SocType::Mariko => 0x214,
            _ => 0x210,
        };
        memory.write_gpu_carveout(4, &[GPU_MAGIC]);
        memory.write_gpu_carveout(0x100, &[SKU_INFO, HDCP_MICROCODE_VERSION, chip_id]);
    }

    /// Checks package 2 and puts its parts into place. Returns the offset of
    /// the kernel's entry point.
    ///
    /// The stack for the boot has only 0x800 bytes, so this must not add to the
    /// needs of the other steps.
    #[inline(never)]
    fn load_package2(&mut self, memory: &mut impl BootMemory) -> u32 {
        const HEADER_SIZE: usize = size_of::<Package2Header>();
        let mut header: Package2Header = bytemuck::pod_read_unaligned(memory.package2(HEADER_SIZE));

        // Packages of custom firmware have no signature and no encryption.
        let config = &mut self.context.boot_config.signed_data;
        if header.signature.iter().all(|&byte| byte == 0) {
            config.disable_package2_signature_verification();
        }
        if header.meta.magic == Package2Meta::MAGIC {
            config.disable_package2_encryption();
        }
        let is_encrypted = !config.is_package2_encryption_disabled();
        if !config.is_package2_signature_verification_disabled() {
            let is_production = self.context.secmon.is_production();
            let is_valid = verify_signature(
                &mut self.devices.engine,
                memory.keys().package2_rsa_modulus(is_production),
                &mut header.signature,
                bytemuck::bytes_of(&header.meta),
            );
            self.check(
                is_valid,
                ErrorInfo::INVALID_PACKAGE2_SIGNATURE,
                "wrong signature of package 2",
            );
        }

        let meta = &mut header.meta;
        if is_encrypted {
            self.decrypt_package2_meta(memory.keys(), meta);
        }
        self.check(
            meta.is_valid(),
            ErrorInfo::INVALID_PACKAGE2_META,
            "wrong header of package 2",
        );
        self.check(
            meta.is_version_valid(),
            ErrorInfo::INVALID_PACKAGE2_VERSION,
            "package 2 needs a newer boot loader",
        );
        if self.is_recovery_boot() {
            let package2 = memory.package2(meta.size() as usize);
            self.package2_hash = self.devices.engine.sha256(package2);
        }

        let mut start = HEADER_SIZE;
        for (&size, hash) in meta.payload_sizes.iter().zip(&meta.payload_hashes) {
            let end = start + size as usize;
            let payload = &memory.package2(end)[start..];
            let is_valid = self.is_payload_valid(payload, hash);
            self.check(
                is_valid,
                ErrorInfo::INVALID_PACKAGE2_PAYLOAD,
                "wrong hash of a part of package 2",
            );
            start = end;
        }

        let key_source = memory.keys().package2_aes_key;
        let mut source = HEADER_SIZE;
        for (index, iv) in meta.payload_ivs.iter().enumerate() {
            let size = meta.payload_sizes[index] as usize;
            if size == 0 {
                continue;
            }
            let offset = meta.payload_offsets[index];
            let (output, input) = memory.package2_payload(source, offset, size);
            if is_encrypted {
                let data = Output::To { output, input };
                self.decrypt_package2(&key_source, meta.key_generation(), data, iv);
            } else {
                output.copy_from_slice(input);
            }
            source += size;
        }
        meta.entrypoint
    }

    /// The first block is the counter. It also has the size and the generation
    /// of the key.
    #[doc(alias = "DecryptPackage2Header")]
    fn decrypt_package2_meta(&mut self, keys: &VolatileKeys, meta: &mut Package2Meta) {
        let iv = meta.header_iv();
        let generation = meta.key_generation();
        let bytes = bytemuck::bytes_of_mut(meta);
        let data = Output::InPlace(bytes);
        self.decrypt_package2(&keys.package2_aes_key, generation, data, &iv);
        bytes[..iv.len()].copy_from_slice(&iv);
    }

    #[doc(alias = "DecryptPackage2")]
    #[doc(alias = "PreparePackage2Key")]
    #[doc(alias = "PrepareMasterKey")]
    fn decrypt_package2(
        &mut self,
        key_source: &AesBlock,
        generation: u8,
        data: Output<'_>,
        iv: &AesBlock,
    ) {
        let generation = usize::from(generation);
        self.check(
            key_generation::is_valid(generation),
            ErrorInfo::INVALID_PACKAGE2_META,
            "unknown key of package 2",
        );
        let slot = key_slots::TEMPORARY;
        let master = if generation == self.context.secmon.key_generation as usize {
            key_slots::MASTER
        } else {
            self.load_master_key(slot, generation);
            slot
        };
        let engine = &mut self.devices.engine;
        engine.set_encrypted_aes_key(slot, master, KeySize::Bits128, key_source);
        engine.aes128_ctr(slot, data, iv);
        engine.clear_aes_key_slot(slot);
    }

    #[doc(alias = "CheckVerifyResult")]
    #[track_caller]
    fn check(&self, is_valid: bool, error: ErrorInfo, message: &'static str) {
        if !is_valid {
            self.fail(error, message);
        }
    }

    /// A hash of zeros fits everything. Custom firmware uses it to save time.
    #[doc(alias = "VerifyPackage2Payloads")]
    #[doc(alias = "VerifyHash")]
    fn is_payload_valid(&mut self, payload: &[u8], hash: &Sha256Hash) -> bool {
        *hash == [0; 32]
            || payload.is_empty()
            || constant_time_eq(&self.devices.engine.sha256(payload), hash)
    }
}

#[cfg(test)]
mod tests {
    use ams_common::TargetFirmware;
    use ams_exo_boot::BctParameters;
    use ams_exo_soc::fuse::{HardwareState, HardwareType};

    use super::*;
    use crate::testing::{Setup, TestKeys, decrypt, encrypt_ctr, saved_events};

    /// Memory in which the boot loader is always done.
    struct TestMemory {
        keys: TestKeys,
        config: BootConfig,
        package2: Vec<u8>,
        payloads: Vec<u8>,
        carveout_words: Vec<(usize, Vec<u32>)>,
        steps: Vec<&'static str>,
    }

    impl TestMemory {
        fn new(package2: Vec<u8>) -> Self {
            Self {
                keys: TestKeys::new(),
                config: Zeroable::zeroed(),
                package2,
                payloads: vec![0; 0x1000],
                carveout_words: Vec::new(),
                steps: Vec::new(),
            }
        }
    }

    impl BootMemory for TestMemory {
        fn keys(&self) -> &VolatileKeys {
            &self.keys.volatile
        }

        fn parameters(&self) -> SecureMonitorParameters {
            SecureMonitorParameters {
                bct_params: BctParameters {
                    bootloader_attributes: BootloaderAttributes::RECOVERY_BOOT,
                    ..Zeroable::zeroed()
                },
                deprecated_boot_reason_value: 0x1234_5678,
                deprecated_boot_reason_state: 0x9A,
                ..Zeroable::zeroed()
            }
        }

        fn bootloader_state(&self) -> BootloaderState {
            BootloaderState::DONE
        }

        fn set_initialized(&mut self) {
            self.steps.push("initialized");
        }

        fn clear_boot_code(&mut self) {
            self.steps.push("clear code");
        }

        fn read_boot_config(&self, config: &mut BootConfig) {
            *config = self.config;
        }

        fn store_warmboot_firmware(&mut self) {
            self.steps.push("warmboot");
        }

        fn load_fatal_program(&mut self, _: SocType) {
            self.steps.push("fatal");
        }

        fn write_gpu_carveout(&mut self, distance: usize, words: &[u32]) {
            self.carveout_words.push((distance, words.to_vec()));
        }

        fn package2(&self, size: usize) -> &[u8] {
            &self.package2[..size]
        }

        fn package2_payload(
            &mut self,
            source: usize,
            offset: u32,
            size: usize,
        ) -> (&mut [u8], &[u8]) {
            (
                &mut self.payloads[offset as usize..][..size],
                &self.package2[source..][..size],
            )
        }

        fn finish(&mut self) {
            self.steps.push("finish");
        }
    }

    const PAYLOADS: [&[u8]; 2] = [&[0xAB; 0x24], &[0xCD; 0x10]];

    /// Builds a package with a kernel at 0x100 and processes at 0x800.
    fn package2(generation: u8, encrypt: impl Fn(&AesBlock, &mut [u8])) -> Vec<u8> {
        let mut setup = Setup::erista();
        let engine = &mut setup.monitor.devices.engine;
        let size = (0x200 + PAYLOADS[0].len() + PAYLOADS[1].len()) as u32;
        let mut iv = [0; 16];
        iv[..4].copy_from_slice(&size.to_le_bytes());
        iv[4] = generation + 1;
        let ivs = [[1; 16], [2; 16], [3; 16]];
        let mut meta = Package2Meta::with_header_iv(iv);
        meta.payload_ivs = ivs;
        meta.magic = Package2Meta::MAGIC;
        meta.entrypoint = 0x104;
        meta.bootloader_version = 1;
        meta.payload_sizes = [PAYLOADS[0].len() as u32, PAYLOADS[1].len() as u32, 0];
        meta.payload_offsets = [0x100, 0x800, 0x900];
        let mut payloads = PAYLOADS.map(<[u8]>::to_vec);
        for (index, payload) in payloads.iter_mut().enumerate() {
            encrypt(&ivs[index], payload);
            meta.payload_hashes[index] = engine.sha256(payload);
        }
        let mut bytes = bytemuck::bytes_of(&meta).to_vec();
        encrypt(&iv, &mut bytes);
        bytes[..16].copy_from_slice(&iv);
        [vec![0; 0x100], bytes, payloads.concat()].concat()
    }

    fn boot(setup: &mut Setup, memory: &mut TestMemory) {
        let current = memory.keys.master_keys[key_generation::CURRENT];
        setup
            .engine
            .set_aes_key(key_slots::MASTER.index(), &current);
        setup.make_bootable();
        setup.monitor.boot(memory);
    }

    #[test]
    fn boots_a_plain_package() {
        let mut setup = Setup::erista();
        let package2 = package2(key_generation::CURRENT as u8, |_, _| {});
        let mut memory = TestMemory::new(package2.clone());
        boot(&mut setup, &mut memory);

        assert_eq!(memory.payloads[0x100..0x124], *PAYLOADS[0]);
        assert_eq!(memory.payloads[0x800..0x810], *PAYLOADS[1]);
        assert_eq!(
            memory.payloads.iter().filter(|&&byte| byte != 0).count(),
            0x34
        );
        let steps = ["clear code", "initialized", "warmboot", "fatal", "finish"];
        assert_eq!(memory.steps, steps);
        let words = [(4, vec![0xC0ED_BBCC]), (0x100, vec![0x83, 2, 0x210])];
        assert_eq!(memory.carveout_words, words);

        let monitor = &mut setup.monitor;
        assert_eq!(monitor.deprecated_boot_reason, 0x9A34_5678);
        let entry = monitor.take_entry_context();
        assert_eq!((entry.address, entry.argument), (0x8000_0104, 0));
        assert_eq!(
            monitor.package2_hash,
            monitor.devices.engine.sha256(&package2)
        );
        assert_eq!(setup.pmc.peek(pmc::SCRATCH1), 0x8001_E000);
    }

    #[test]
    fn boots_mariko() {
        let mut setup = Setup::new(HardwareType::Iowa, TargetFirmware::CURRENT);
        let mut memory = TestMemory::new(package2(0, |_, _| {}));
        let slots = [key_slots::MARIKO_KEK, key_slots::SECURE_BOOT];
        for slot in slots {
            setup.engine.set_aes_key(slot.index(), &[0x5A; 16]);
        }
        let kek_source = &memory.keys.volatile.mariko_prod_master_kek_source;
        let master_kek = decrypt(&[0x5A; 16], kek_source);
        memory.keys.set_master_key_source(&master_kek);
        setup.make_bootable();
        setup.monitor.boot(&mut memory);
        assert_eq!(setup.pmc.peek(pmc::SECURE_SCRATCH119), 0x8001_E000);
        assert_eq!(memory.carveout_words[1].1[2], 0x214);
    }

    #[test]
    fn decrypts_a_package_with_an_old_key() {
        let mut setup = Setup::erista();
        let keys = TestKeys::new();
        let generation = key_generation::V5_0_0;
        let master_key = keys.master_keys[generation];
        let key = decrypt(&master_key, &keys.volatile.package2_aes_key);
        let package2 = package2(generation as u8, |iv, data| encrypt_ctr(&key, iv, data));
        assert_ne!(package2[0x200..0x224], *PAYLOADS[0]);
        let mut memory = TestMemory::new(package2);
        boot(&mut setup, &mut memory);
        assert_eq!(memory.payloads[0x100..0x124], *PAYLOADS[0]);
        assert_eq!(memory.payloads[0x800..0x810], *PAYLOADS[1]);
        let slot = key_slots::TEMPORARY.index();
        assert_eq!(setup.engine.aes_slot(slot).key, [0; 32]);
    }

    fn boot_with(change: impl FnOnce(&mut [u8])) {
        let mut setup = Setup::erista();
        let mut package2 = package2(key_generation::CURRENT as u8, |_, _| {});
        change(&mut package2);
        boot(&mut setup, &mut TestMemory::new(package2));
    }

    #[test]
    #[should_panic(expected = "wrong signature of package 2")]
    fn refuses_a_wrong_signature() {
        boot_with(|package2| package2[0x10] = 1);
    }

    #[test]
    #[should_panic(expected = "wrong hash of a part of package 2")]
    fn refuses_a_changed_payload() {
        boot_with(|package2| package2[0x204] ^= 1);
    }

    #[test]
    #[should_panic(expected = "unknown key of package 2")]
    fn refuses_an_unknown_key() {
        boot_with(|package2| {
            package2[0x104] = 0x40;
            package2[0x150] = 0;
        });
    }

    #[test]
    #[should_panic(expected = "package 2 needs a newer boot loader")]
    fn refuses_a_new_package() {
        boot_with(|package2| package2[0x15D] = 0xFF);
    }

    #[test]
    fn a_boot_config_needs_a_signature() {
        let mut setup = Setup::new(HardwareType::Icosa, TargetFirmware::CURRENT);
        let mut memory = TestMemory::new(Vec::new());
        memory.config.data.flags1[0] = 0b110;
        memory.config.signed_data.flags = 0b11;
        memory.keys.volatile.boot_config_rsa_modulus = [0xFF; 0x100];
        setup.monitor.load_boot_config(&memory);
        let config = setup.monitor.context.boot_config;
        assert_eq!((config.data.flags1[0], config.signed_data.flags), (0, 0));

        let secmon = &mut setup.monitor.context.secmon;
        secmon.set_fuse_info(HardwareType::Icosa, HardwareState::Development);
        setup.monitor.load_boot_config(&memory);
        let config = setup.monitor.context.boot_config;
        assert_eq!((config.data.flags1[0], config.signed_data.flags), (6, 0));
        assert!(setup.monitor.is_serror_debug_enabled());
    }

    #[test]
    fn starts_the_counter_after_its_value_is_set() {
        let setup = Setup::erista();
        setup.bus.take();
        setup.monitor.enable_system_counter(0x12_3456_789A);
        let expected = [
            ("sysctr0", 0x8, 0x3456_789A),
            ("sysctr0", 0xC, 0x12),
            ("sysctr0", 0x0, 3),
        ];
        assert_eq!(saved_events(&setup.bus), expected);
    }
}
