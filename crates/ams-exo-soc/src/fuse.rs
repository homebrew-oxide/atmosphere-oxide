// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The fuses, which tell the console type and hold per console values.

use ams_common::TargetFirmware;
use ams_reg::{Register, Registers};
use ams_tegra::Switch;
use ams_tegra::clkrst::ClkRst;
use ams_tegra::pmc::{self, Pmc};
use ams_util::Timer;

use crate::clkrst::ClockController;
use crate::pmic::Regulator;

#[path = "fuse_registers.rs"]
pub mod registers;

use registers::{Access, Command, Fuse, STATE_IDLE, Visibility, WriteStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareType {
    Icosa = 0,
    Copper = 1,
    Hoag = 2,
    Iowa = 3,
    Calcio = 4,
    Aula = 5,
    Undefined = 0xF,
}

impl HardwareType {
    #[doc(alias = "GetSocType")]
    pub const fn soc_type(self) -> SocType {
        match self {
            Self::Icosa | Self::Copper => SocType::Erista,
            Self::Iowa | Self::Hoag | Self::Calcio | Self::Aula => SocType::Mariko,
            Self::Undefined => SocType::Undefined,
        }
    }
}

/// The two versions of the Tegra X1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocType {
    Erista = 0,
    Mariko = 1,
    Undefined = 0xF,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareState {
    Development = 0,
    Production = 1,
    Undefined = 2,
}

/// The patch level of the boot ROM, with the SoC type from bit 12 on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PatchVersion(pub u32);

impl PatchVersion {
    #[doc(alias = "PatchVersion_Odnx02A2")]
    pub const ODNX02A2: Self = Self((SocType::Erista as u32) << 12 | 0x07F);
}

/// The memory chips of the console.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DramId(pub u32);

#[rustfmt::skip]
impl DramId {
    pub const ICOSA_SAMSUNG_4GB: Self = Self(0);
    pub const ICOSA_HYNIX_4GB: Self = Self(1);
    pub const ICOSA_MICRON_4GB: Self = Self(2);
    pub const IOWA_HYNIX_1Y_4GB: Self = Self(3);
    pub const ICOSA_SAMSUNG_6GB: Self = Self(4);
    pub const HOAG_HYNIX_1Y_4GB: Self = Self(5);
    pub const AULA_HYNIX_1Y_4GB: Self = Self(6);
    pub const DEPRECATED_7: Self = Self(7);
    pub const IOWA_SAMSUNG_4GB: Self = Self(8);
    pub const IOWA_SAMSUNG_8GB: Self = Self(9);
    pub const IOWA_HYNIX_4GB: Self = Self(10);
    pub const IOWA_MICRON_4GB: Self = Self(11);
    pub const HOAG_SAMSUNG_4GB: Self = Self(12);
    pub const HOAG_SAMSUNG_8GB: Self = Self(13);
    pub const HOAG_HYNIX_4GB: Self = Self(14);
    pub const HOAG_MICRON_4GB: Self = Self(15);
    pub const DEPRECATED_16: Self = Self(16);
    pub const IOWA_SAMSUNG_1Y_4GB_X: Self = Self(17);
    pub const IOWA_SAMSUNG_1Y_8GB_X: Self = Self(18);
    pub const HOAG_SAMSUNG_1Y_4GB_X: Self = Self(19);
    pub const IOWA_SAMSUNG_1Z_4GB: Self = Self(20);
    pub const HOAG_SAMSUNG_1Z_4GB: Self = Self(21);
    pub const AULA_SAMSUNG_1Z_4GB: Self = Self(22);
    pub const HOAG_SAMSUNG_1Y_8GB_X: Self = Self(23);
    pub const AULA_SAMSUNG_1Y_4GB_X: Self = Self(24);
    pub const IOWA_MICRON_1Y_4GB: Self = Self(25);
    pub const HOAG_MICRON_1Y_4GB: Self = Self(26);
    pub const AULA_MICRON_1Y_4GB: Self = Self(27);
    pub const AULA_SAMSUNG_1Y_8GB_X: Self = Self(28);
    pub const IOWA_X1X2_SAMSUNG_4GB: Self = Self(29);
    pub const HOAG_X1X2_SAMSUNG_4GB: Self = Self(30);
    pub const AULA_X1X2_SAMSUNG_4GB: Self = Self(31);
    pub const IOWA_SAMSUNG_4GB_Y: Self = Self(32);
    pub const HOAG_SAMSUNG_4GB_Y: Self = Self(33);
    pub const AULA_SAMSUNG_4GB_Y: Self = Self(34);

    #[doc(alias = "DramId_Count")]
    pub const COUNT: usize = 35;
}

/// The unique id of the SoC, in the layout that the boot ROM uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootEcid(pub [u32; 4]);

/// The first firmware for each number of burnt fuses, from 1 up.
#[doc(alias = "FuseVersionIncrementFirmwares")]
const FUSE_VERSION_FIRMWARES: [TargetFirmware; 25] = [
    TargetFirmware::V1_0_0,
    TargetFirmware::V2_0_0,
    TargetFirmware::V3_0_0,
    TargetFirmware::V3_0_2,
    TargetFirmware::V4_0_0,
    TargetFirmware::V5_0_0,
    TargetFirmware::V6_0_0,
    TargetFirmware::V6_2_0,
    TargetFirmware::V7_0_0,
    TargetFirmware::V8_1_0,
    TargetFirmware::V9_0_0,
    TargetFirmware::V9_1_0,
    TargetFirmware::V10_0_0,
    TargetFirmware::V11_0_0,
    TargetFirmware::V12_0_2,
    TargetFirmware::V13_2_1,
    TargetFirmware::V15_0_0,
    TargetFirmware::V16_0_0,
    TargetFirmware::V17_0_0,
    TargetFirmware::V19_0_0,
    TargetFirmware::V20_0_0,
    TargetFirmware::V21_0_0,
    TargetFirmware::V22_0_0,
    TargetFirmware::V23_0_0,
    TargetFirmware::V23_5_0,
];

/// Returns how many fuses a firmware burns.
#[doc(alias = "GetExpectedFuseVersion")]
pub fn expected_fuse_version(firmware: TargetFirmware) -> u32 {
    FUSE_VERSION_FIRMWARES.partition_point(|first| *first <= firmware) as u32
}

const fn bits(value: u32, offset: u32, count: u32) -> u32 {
    (value >> offset) & ((1 << count) - 1)
}

/// The word of the ODM fuses with the console type.
#[derive(Clone, Copy)]
struct OdmWord4(u32);

impl OdmWord4 {
    fn hardware_type(self) -> HardwareType {
        match bits(self.0, 2, 1) | bits(self.0, 8, 1) << 1 | bits(self.0, 16, 4) << 2 {
            0x01 => HardwareType::Icosa,
            0x02 => HardwareType::Calcio,
            0x04 => HardwareType::Iowa,
            0x08 => HardwareType::Hoag,
            0x10 => HardwareType::Aula,
            _ => HardwareType::Undefined,
        }
    }

    fn hardware_state(self) -> HardwareState {
        match bits(self.0, 0, 2) | bits(self.0, 9, 1) << 2 {
            3 => HardwareState::Development,
            4 => HardwareState::Production,
            _ => HardwareState::Undefined,
        }
    }

    fn is_retail_interactive_display(self) -> bool {
        bits(self.0, 10, 1) != 0
    }

    fn format_version(self) -> u32 {
        bits(self.0, 11, 1)
    }

    fn dram_id(self) -> DramId {
        DramId(bits(self.0, 3, 5) | bits(self.0, 12, 3) << 5)
    }
}

/// Packs the 5 characters of the lot code, which are digits to base 36.
#[doc(alias = "CompressLotCode")]
fn compress_lot_code(lot_code: u32) -> u32 {
    (0..5)
        .rev()
        .fold(0u32, |code, index| code * 36 + bits(lot_code, index * 6, 6))
}

/// The fuse controller.
#[derive(Debug)]
#[doc(alias = "fuse")]
pub struct Fuses<R> {
    registers: R,
}

impl<R: Registers<Fuse>> Fuses<R> {
    pub const fn new(registers: R) -> Self {
        Self { registers }
    }

    /// Hides the private key and lets only the secure world write.
    #[doc(alias = "SetWriteSecureOnly")]
    pub fn set_write_secure_only(&self) {
        self.registers.write_fields(
            registers::PRIVATEKEYDISABLE,
            registers::PRIVATEKEYDISABLE_TZ_STICKY_BIT_VAL.value(Visibility::Invisible),
        );
    }

    /// Prevents that fuses are burnt until the next reset.
    #[doc(alias = "Lockout")]
    pub fn lock_programming(&self) {
        self.registers.write_fields(
            registers::DISABLEREGPROGRAM,
            registers::DISABLEREGPROGRAM_VAL.value(Switch::Enable),
        );
    }

    fn is_idle(&self) -> bool {
        self.registers
            .get(registers::FUSECTRL, registers::FUSECTRL_STATE)
            == STATE_IDLE
    }

    /// Reads a word of the fuse array itself.
    ///
    /// # Panics
    ///
    /// Panics if the controller is busy.
    #[doc(alias = "ReadWord")]
    pub fn read_word(&self, address: u32, timer: &impl Timer) -> u32 {
        assert!(self.is_idle(), "fuse array is busy");
        self.registers.write(registers::FUSEADDR, address);
        self.registers.modify(
            registers::FUSECTRL,
            registers::FUSECTRL_CMD.value(Command::Read),
        );
        timer.wait_us(1);
        while !self.is_idle() {}
        self.registers.read(registers::FUSERDATA)
    }

    /// Returns a word of the fuses that Nintendo assigns.
    ///
    /// # Panics
    ///
    /// Panics if the SoC does not have the word.
    #[doc(alias = "GetOdmWord")]
    pub fn odm_word(&self, index: usize) -> u32 {
        let soc_type = match index {
            0..8 => SocType::Erista,
            _ => self.soc_type(),
        };
        self.registers.read(odm_register(index, soc_type))
    }

    fn odm_word4(&self) -> OdmWord4 {
        OdmWord4(self.registers.read(odm_register(4, SocType::Erista)))
    }

    #[doc(alias = "GetDramId")]
    pub fn dram_id(&self) -> DramId {
        self.odm_word4().dram_id()
    }

    /// Returns the secure boot key, or `None` if it cannot be read.
    #[doc(alias = "GetSecureBootKey")]
    pub fn secure_boot_key(&self) -> Option<[u8; 16]> {
        let mut key = [0; 16];
        let mut is_visible = false;
        for (index, bytes) in key.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let word = self.registers.read(registers::PRIVATE_KEY.add(index * 4));
            is_visible |= word != u32::MAX;
            *bytes = word.to_le_bytes();
        }
        is_visible.then_some(key)
    }

    #[doc(alias = "GetEcid")]
    pub fn ecid(&self) -> BootEcid {
        let chip = self.chip_id();
        let reserved = bits(self.registers.read(registers::OPT_OPS_RESERVED), 0, 6);
        let vendor = bits(self.registers.read(registers::OPT_VENDOR_CODE), 0, 4);
        let lot1 = bits(self.registers.read(registers::OPT_LOT_CODE_1), 0, 28);
        BootEcid([
            lot1 << 30 | chip.wafer << 24 | chip.x << 15 | chip.y << 6 | reserved,
            chip.lot0 << 26 | lot1 >> 2,
            chip.fab << 26 | chip.lot0 >> 6,
            vendor,
        ])
    }

    /// Returns the same information as [`Fuses::ecid`] in less bits.
    #[doc(alias = "GetDeviceId")]
    pub fn device_id(&self) -> u64 {
        let chip = self.chip_id();
        let lot_code = bits(compress_lot_code(chip.lot0), 0, 26);
        u64::from(chip.y)
            | u64::from(chip.x) << 9
            | u64::from(chip.wafer) << 18
            | u64::from(lot_code) << 24
            | u64::from(chip.fab) << 50
    }

    fn chip_id(&self) -> ChipId {
        ChipId {
            fab: bits(self.registers.read(registers::OPT_FAB_CODE), 0, 6),
            lot0: self.registers.read(registers::OPT_LOT_CODE_0),
            wafer: bits(self.registers.read(registers::OPT_WAFER_ID), 0, 6),
            x: bits(self.registers.read(registers::OPT_X_COORDINATE), 0, 9),
            y: bits(self.registers.read(registers::OPT_Y_COORDINATE), 0, 9),
        }
    }

    #[doc(alias = "GetHardwareType")]
    pub fn hardware_type(&self) -> HardwareType {
        self.odm_word4().hardware_type()
    }

    #[doc(alias = "GetHardwareState")]
    pub fn hardware_state(&self) -> HardwareState {
        self.odm_word4().hardware_state()
    }

    /// Returns true unless this is a development unit.
    #[doc(alias = "IsProduction")]
    #[doc(alias = "IsProductionForVersionCheck")]
    #[doc(alias = "IsProductionForPublicKey")]
    pub fn is_production(&self) -> bool {
        self.hardware_state() != HardwareState::Development
    }

    #[doc(alias = "GetSocType")]
    pub fn soc_type(&self) -> SocType {
        self.hardware_type().soc_type()
    }

    #[doc(alias = "GetPatchVersion")]
    pub fn patch_version(&self) -> PatchVersion {
        let patch = self.registers.read(registers::SOC_SPEEDO_1_CALIB);
        PatchVersion((self.soc_type() as u32) << 12 | patch)
    }

    /// Returns true if the console is a display unit for shops.
    #[doc(alias = "GetRetailInteractiveDisplayState")]
    pub fn is_retail_interactive_display(&self) -> bool {
        self.odm_word4().is_retail_interactive_display()
    }

    #[doc(alias = "GetRegulator")]
    pub fn regulator(&self) -> Regulator {
        match self.soc_type() {
            SocType::Mariko if self.odm_word(28) & 1 == 0 => Regulator::MarikoMax77812A,
            SocType::Mariko => Regulator::MarikoMax77812B,
            _ => Regulator::EristaMax77621,
        }
    }

    /// Returns the generation of the key that personalizes device keys.
    #[doc(alias = "GetDeviceUniqueKeyGeneration")]
    pub fn device_unique_key_generation(&self) -> u32 {
        match self.has_new_format() {
            true => bits(self.odm_word(2), 0, 5),
            false => 0,
        }
    }

    #[doc(alias = "IsNewFuseFormat")]
    fn has_new_format(&self) -> bool {
        const MAGIC: [u32; 2] = [0x8E61_ECAE, 0xF2BA_3BB2];
        self.soc_type() != SocType::Erista
            || self.odm_word4().format_version() != 0
                && [self.odm_word(0), self.odm_word(1)] == MAGIC
    }

    /// Returns how many of the fuses against downgrades are burnt.
    #[doc(alias = "GetFuseVersion")]
    pub fn fuse_version(&self) -> u32 {
        self.odm_word(7).count_ones()
    }

    /// Returns true if the boot ROM has a fix for its USB recovery mode.
    ///
    /// This reads the fuse array, so keep the result.
    #[doc(alias = "HasRcmVulnerabilityPatch")]
    pub fn has_rcm_vulnerability_patch(&self, timer: &impl Timer) -> bool {
        /// The code that the fix replaces.
        const PATCHED_ADDRESS: u32 = 0x769A;

        if self.soc_type() != SocType::Erista {
            return true;
        }
        // Some patched units use another USB controller instead.
        if self.registers.read(registers::RESERVED_SW) & 0x80 != 0 {
            return true;
        }

        let mut size = bits(
            self.registers.read(registers::FIRST_BOOTROM_PATCH_SIZE),
            0,
            7,
        );
        let mut address = 191u32;
        while size != 0 {
            let header = self.read_word(address, timer);
            for index in 1..=bits(header, 16, 4) {
                let patch = self.read_word(address.wrapping_sub(index), timer);
                if (patch >> 16) * 2 == PATCHED_ADDRESS {
                    return true;
                }
            }
            address = address.wrapping_sub(size);
            size = header >> 25;
        }
        false
    }

    #[doc(alias = "IsOdmProductionMode")]
    pub fn is_odm_production_mode(&self) -> bool {
        self.registers.get(
            registers::SECURITY_MODE,
            registers::SECURITY_MODE_SECURITY_MODE,
        ) == Switch::Enable
    }

    /// Does what the boot ROM does after a wake up, without overriding a fuse.
    #[doc(alias = "ConfigureFuseBypass")]
    pub fn configure_bypass(
        &self,
        clocks: &ClockController<impl Registers<ClkRst>>,
        pmc: &impl Registers<Pmc>,
    ) {
        clocks.set_fuse_visibility(true);

        let enable = registers::DISABLEREGPROGRAM_VAL.value(Switch::Enable);
        if self.registers.has(registers::DISABLEREGPROGRAM, enable) {
            return;
        }

        self.registers.modify(
            registers::WRITE_ACCESS_SW,
            registers::WRITE_ACCESS_SW_CTRL.value(Access::ReadWrite)
                | registers::WRITE_ACCESS_SW_STATUS.value(WriteStatus::Write),
        );
        let bypass = registers::FUSEBYPASS_VAL.value(Switch::Enable);
        self.registers.write_fields(registers::FUSEBYPASS, bypass);
        self.registers.modify(
            registers::WRITE_ACCESS_SW,
            registers::WRITE_ACCESS_SW_CTRL.value(Access::ReadOnly),
        );

        // The boot ROM has two bugs here. It enables the bypass again instead of
        // turning it off, and it clears the sticky bit that blocks programming,
        // which has no effect.
        self.registers.write_fields(registers::FUSEBYPASS, bypass);
        self.registers.modify(
            registers::DISABLEREGPROGRAM,
            registers::DISABLEREGPROGRAM_VAL.value(Switch::Disable),
        );

        let sticky_bit = registers::PRIVATEKEYDISABLE_TZ_STICKY_BIT_VAL;
        let visibility = sticky_bit.get(pmc.read(pmc::SECURE_SCRATCH21));
        self.registers
            .modify(registers::PRIVATEKEYDISABLE, sticky_bit.value(visibility));
        pmc.modify(
            pmc::SEC_DISABLE2,
            pmc::SEC_DISABLE2_WRITE21.value(ams_tegra::Power::On),
        );
    }
}

struct ChipId {
    fab: u32,
    lot0: u32,
    wafer: u32,
    x: u32,
    y: u32,
}

#[doc(alias = "GetOdmWordImpl")]
fn odm_register(index: usize, soc_type: SocType) -> Register<Fuse> {
    let (first, start) = match (index, soc_type) {
        (0..8, _) => (registers::RESERVED_ODM_0, 0),
        (8..22, SocType::Mariko) => (registers::RESERVED_ODM_8, 8),
        (22..25, SocType::Mariko) => (registers::RESERVED_ODM_22, 22),
        (25, SocType::Mariko) => (registers::RESERVED_ODM_25, 25),
        (26..29, SocType::Mariko) => (registers::RESERVED_ODM_26, 26),
        (29, SocType::Mariko) => (registers::RESERVED_ODM_29, 29),
        _ => panic!("no such ODM fuse"),
    };
    first.add((index - start) * 4)
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::{Block, Bus};

    use super::*;

    fn fuses(odm_word4: u32) -> (Bus, Block<Fuse>, Fuses<Block<Fuse>>) {
        let bus = Bus::new();
        let registers = bus.block("fuse");
        registers.preset(odm_register(4, SocType::Erista), odm_word4);
        registers.preset(registers::FUSECTRL, STATE_IDLE << 16);
        (bus, registers.clone(), Fuses::new(registers))
    }

    const ICOSA: u32 = 1 << 2;
    const IOWA: u32 = 1 << 16;

    #[test]
    fn fuse_versions() {
        assert!(FUSE_VERSION_FIRMWARES.is_sorted());
        for (firmware, version) in [
            (TargetFirmware::from_raw(0), 0),
            (TargetFirmware::V1_0_0, 1),
            (TargetFirmware::V3_0_1, 3),
            (TargetFirmware::V3_0_2, 4),
            (TargetFirmware::V11_0_0, 14),
            (TargetFirmware::V23_6_0, 25),
        ] {
            assert_eq!(expected_fuse_version(firmware), version, "{firmware:?}");
        }
    }

    #[test]
    fn hardware_types() {
        for (word, hardware, soc) in [
            (ICOSA, HardwareType::Icosa, SocType::Erista),
            (1 << 8, HardwareType::Calcio, SocType::Mariko),
            (IOWA, HardwareType::Iowa, SocType::Mariko),
            (2 << 16, HardwareType::Hoag, SocType::Mariko),
            (4 << 16, HardwareType::Aula, SocType::Mariko),
            (0, HardwareType::Undefined, SocType::Undefined),
            (ICOSA | IOWA, HardwareType::Undefined, SocType::Undefined),
        ] {
            let (_, _, fuses) = fuses(word);
            assert_eq!(fuses.hardware_type(), hardware);
            assert_eq!(fuses.soc_type(), soc);
        }
        assert_eq!(fuses(0b11).2.hardware_state(), HardwareState::Development);
        assert_eq!(fuses(1 << 9).2.hardware_state(), HardwareState::Production);
        assert_eq!(fuses(0).2.hardware_state(), HardwareState::Undefined);
        assert!(fuses(0).2.is_production());
        assert!(!fuses(0b11).2.is_production());
        assert_eq!(fuses(0b10 << 3 | 1 << 12).2.dram_id(), DramId(0x22));
    }

    #[test]
    fn odm_words_depend_on_the_soc() {
        for (index, offset) in [
            (0, 0x1C8),
            (7, 0x1E4),
            (8, 0x098),
            (21, 0x0CC),
            (22, 0x11C),
            (24, 0x124),
            (25, 0x144),
            (26, 0x238),
            (28, 0x240),
            (29, 0x294),
        ] {
            assert_eq!(odm_register(index, SocType::Mariko).offset(), offset);
        }
        let (_, registers, mariko) = fuses(IOWA);
        assert_eq!(mariko.regulator(), Regulator::MarikoMax77812A);
        registers.preset(odm_register(28, SocType::Mariko), 1);
        assert_eq!(mariko.regulator(), Regulator::MarikoMax77812B);
        assert_eq!(fuses(ICOSA).2.regulator(), Regulator::EristaMax77621);
    }

    #[test]
    #[should_panic = "no such ODM fuse"]
    fn erista_has_eight_odm_words() {
        fuses(ICOSA).2.odm_word(8);
    }

    #[test]
    fn device_key_generation_needs_the_new_format() {
        let (_, registers, erista) = fuses(ICOSA | 1 << 11);
        registers.preset(odm_register(2, SocType::Erista), 0xFFE5);
        assert_eq!(erista.device_unique_key_generation(), 0);
        registers.preset(odm_register(0, SocType::Erista), 0x8E61_ECAE);
        registers.preset(odm_register(1, SocType::Erista), 0xF2BA_3BB2);
        assert_eq!(erista.device_unique_key_generation(), 5);

        let (_, registers, mariko) = fuses(IOWA);
        registers.preset(odm_register(2, SocType::Mariko), 7);
        assert_eq!(mariko.device_unique_key_generation(), 7);
    }

    #[test]
    fn chip_ids() {
        let (_, registers, fuses) = fuses(ICOSA);
        registers.preset(registers::OPT_VENDOR_CODE, 0xF1);
        registers.preset(registers::OPT_FAB_CODE, 0xC2);
        registers.preset(registers::OPT_LOT_CODE_0, 0x0104_2083);
        registers.preset(registers::OPT_LOT_CODE_1, 0x7);
        registers.preset(registers::OPT_WAFER_ID, 0x43);
        registers.preset(registers::OPT_X_COORDINATE, 0x204);
        registers.preset(registers::OPT_Y_COORDINATE, 0x205);
        registers.preset(registers::OPT_OPS_RESERVED, 0x46);
        assert_eq!(
            fuses.ecid(),
            BootEcid([
                0xC000_0000 | 3 << 24 | 4 << 15 | 5 << 6 | 6,
                0x83 << 26 | 1,
                2 << 26 | 0x0104_2083 >> 6,
                1
            ])
        );
        // The digits of the lot code are 1, 1, 2, 2, 3.
        let lot_code: u64 = (((36 + 1) * 36 + 2) * 36 + 2) * 36 + 3;
        assert_eq!(
            fuses.device_id(),
            2 << 50 | lot_code << 24 | 3 << 18 | 4 << 9 | 5
        );
    }

    #[test]
    fn secure_boot_key_can_be_hidden() {
        let (_, registers, fuses) = fuses(ICOSA);
        for index in 0..4 {
            registers.preset(registers::PRIVATE_KEY.add(index * 4), u32::MAX);
        }
        assert_eq!(fuses.secure_boot_key(), None);
        registers.preset(registers::PRIVATE_KEY, 0x0403_0201);
        let key = fuses.secure_boot_key().unwrap();
        assert_eq!(key[..5], [1, 2, 3, 4, 0xFF]);
    }

    #[test]
    fn finds_boot_rom_patches() {
        assert!(
            fuses(IOWA)
                .2
                .has_rcm_vulnerability_patch(&Bus::new().timer())
        );

        let (bus, registers, fuses) = fuses(ICOSA);
        assert!(!fuses.has_rcm_vulnerability_patch(&bus.timer()));
        assert!(bus.take_writes().is_empty());

        // The first patch set has one patch, the second has two.
        registers.preset(registers::FIRST_BOOTROM_PATCH_SIZE, 10);
        let sets = [5 << 25 | 1 << 16, 0x1111 << 16, 2 << 16, 0x2222 << 16];
        registers.script(registers::FUSERDATA, sets.into_iter().chain([0x3333 << 16]));
        assert!(!fuses.has_rcm_vulnerability_patch(&bus.timer()));
        let addresses = bus.take_writes().into_iter();
        let addresses = addresses.filter(|write| write.1 == registers::FUSEADDR.offset());
        let addresses: std::vec::Vec<_> = addresses.map(|write| write.2).collect();
        assert_eq!(addresses, [191, 190, 181, 180, 179]);

        registers.script(
            registers::FUSERDATA,
            sets.into_iter().chain([(0x769A / 2) << 16]),
        );
        assert!(fuses.has_rcm_vulnerability_patch(&bus.timer()));

        registers.preset(registers::RESERVED_SW, 0x80);
        assert!(fuses.has_rcm_vulnerability_patch(&bus.timer()));
    }

    #[test]
    fn bypass_keeps_the_order_of_the_boot_rom() {
        let (bus, registers, fuses) = fuses(ICOSA);
        let pmc = bus.block("pmc");
        pmc.preset(pmc::SECURE_SCRATCH21, 1 << 4);
        let clocks = ClockController::new(bus.block("car"));
        fuses.configure_bypass(&clocks, &pmc);
        assert_eq!(
            bus.take_writes(),
            [
                ("car", 0x048, 1 << 28),
                ("fuse", 0x030, 1 << 16),
                ("fuse", 0x024, 1),
                ("fuse", 0x030, 1 << 16 | 1),
                ("fuse", 0x024, 1),
                ("fuse", 0x02C, 0),
                ("fuse", 0x028, 1 << 4),
                ("pmc", pmc::SEC_DISABLE2.offset(), 1 << 26)
            ]
        );

        registers.preset(registers::DISABLEREGPROGRAM, 1);
        fuses.configure_bypass(&clocks, &pmc);
        assert_eq!(bus.take_writes().len(), 1);
    }
}
