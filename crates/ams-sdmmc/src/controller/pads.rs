// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Electrical settings that differ between the controllers and the two
//! versions of the SoC.

use ams_reg::{FieldSet, Register, Registers};
use ams_tegra::Switch;
use ams_tegra::apb_misc::{self, ApbMisc};

use super::Instance;
use crate::{BusPower, Environment, Location, Soc};

const APB_MISC: Location<ApbMisc> = Location::new(0x7000_0000);

impl Instance {
    #[doc(alias = "GetOutboundTapValue")]
    pub(super) const fn outbound_tap(self, soc: Soc) -> u32 {
        match (self, soc) {
            (Self::Sdmmc1, Soc::Mariko) => 0xE,
            (Self::Sdmmc1, Soc::Erista) => 0x2,
            (Self::Sdmmc2 | Self::Sdmmc4, Soc::Mariko) => 0xD,
            (Self::Sdmmc2 | Self::Sdmmc4, Soc::Erista) => 0x8,
        }
    }

    #[doc(alias = "GetDefaultInboundTapValue")]
    pub(super) const fn default_inbound_tap(self, soc: Soc) -> u8 {
        match (self, soc) {
            (_, Soc::Mariko) => 0xB,
            (Self::Sdmmc1, Soc::Erista) => 0x4,
            (Self::Sdmmc2 | Self::Sdmmc4, Soc::Erista) => 0x0,
        }
    }

    #[doc(alias = "GetVrefSelValue")]
    pub(super) const fn reference_voltage(self, soc: Soc) -> u32 {
        match (self, soc) {
            (Self::Sdmmc1, Soc::Mariko) => 0x0,
            _ => 0x7,
        }
    }

    /// Returns the calibration offsets for pull-down and pull-up.
    ///
    /// # Panics
    ///
    /// Panics if the bus of this controller cannot have that voltage.
    #[doc(alias = "GetAutoCalOffsets")]
    pub(super) fn calibration_offsets(self, soc: Soc, bus_power: BusPower) -> (u32, u32) {
        match (self, soc, bus_power) {
            (Self::Sdmmc1, Soc::Mariko, BusPower::V1_8) => (6, 6),
            (Self::Sdmmc1, Soc::Mariko, BusPower::V3_3) => (0, 0),
            (Self::Sdmmc1, Soc::Erista, BusPower::V1_8) => (0x7B, 0x7B),
            (Self::Sdmmc1, Soc::Erista, BusPower::V3_3) => (0x7D, 0),
            (Self::Sdmmc2 | Self::Sdmmc4, _, BusPower::V1_8) => (5, 5),
            _ => panic!("{self:?} has no calibration for {bus_power:?}"),
        }
    }

    #[doc(alias = "SetPad")]
    pub(super) fn initialize_pads(self, environment: &impl Environment) {
        use apb_misc::{
            GP_EMMC4_PAD_CFGPADCTRL, GP_EMMC4_PAD_CFGPADCTRL_CFG2TMC_EMMC4_PAD_E_SCH as SCHMITT,
            GP_EMMC4_PAD_PUPD_CFGPADCTRL,
            GP_EMMC4_PAD_PUPD_CFGPADCTRL_CFG2TMC_EMMC4_PAD_CLK_PUPD_PULLD as CLOCK_DOWN,
            GP_EMMC4_PAD_PUPD_CFGPADCTRL_CFG2TMC_EMMC4_PAD_CMD_PUPD_PULLU as COMMAND_UP,
            GP_EMMC4_PAD_PUPD_CFGPADCTRL_CFG2TMC_EMMC4_PAD_DQS_PUPD_PULLD as STROBE_DOWN,
        };

        if self == Self::Sdmmc4 && environment.soc() == Soc::Mariko {
            let registers = environment.registers(APB_MISC);
            registers.modify(GP_EMMC4_PAD_CFGPADCTRL, SCHMITT.value(Switch::Enable));
            registers.modify(
                GP_EMMC4_PAD_PUPD_CFGPADCTRL,
                COMMAND_UP.value(0) | CLOCK_DOWN.value(0) | STROBE_DOWN.value(0),
            );
            registers.read(GP_EMMC4_PAD_PUPD_CFGPADCTRL);
        }
    }

    /// Ends the state that kept the pads stable during sleep.
    pub(super) fn clear_pad_parked(self, environment: &impl Environment) {
        use apb_misc::{
            GP_EMMC2_PAD_CFGPADCTRL, GP_EMMC2_PAD_CFGPADCTRL_MISC2PMC_EMMC2_ALL_PARK as PARK2,
            GP_EMMC4_PAD_CFGPADCTRL, GP_EMMC4_PAD_CFGPADCTRL_MISC2PMC_EMMC4_ALL_PARK as PARK4,
        };

        match (self, environment.soc()) {
            (Self::Sdmmc2, Soc::Erista) => {
                modify(environment, GP_EMMC2_PAD_CFGPADCTRL, PARK2.value(0));
            }
            (Self::Sdmmc4, _) => modify(environment, GP_EMMC4_PAD_CFGPADCTRL, PARK4.value(0)),
            (Self::Sdmmc1, _) | (Self::Sdmmc2, Soc::Mariko) => {}
        }
    }

    pub(super) fn set_slew_codes(self, environment: &impl Environment) {
        use apb_misc::{
            GP_SDMMC1_PAD_CFGPADCTRL,
            GP_SDMMC1_PAD_CFGPADCTRL_CFG2TMC_SDMMC1_CLK_CFG_CAL_DRVDN_SLWF as FALLING,
            GP_SDMMC1_PAD_CFGPADCTRL_CFG2TMC_SDMMC1_CLK_CFG_CAL_DRVDN_SLWR as RISING,
        };

        if self == Self::Sdmmc1 && environment.soc() == Soc::Erista {
            modify(
                environment,
                GP_SDMMC1_PAD_CFGPADCTRL,
                RISING.value(1) | FALLING.value(1),
            );
        }
    }

    /// Sets a drive strength that works without calibration.
    #[doc(alias = "SetDriveStrengthToDefaultValues")]
    pub(super) fn set_default_drive_strength(
        self,
        environment: &impl Environment,
        bus_power: BusPower,
    ) {
        use apb_misc::{
            GP_EMMC2_PAD_CFGPADCTRL,
            GP_EMMC2_PAD_CFGPADCTRL_CFG2TMC_EMMC2_PAD_DRVDN_COMP as EMMC2_DOWN,
            GP_EMMC2_PAD_CFGPADCTRL_CFG2TMC_EMMC2_PAD_DRVUP_COMP as EMMC2_UP,
            GP_EMMC4_PAD_CFGPADCTRL,
            GP_EMMC4_PAD_CFGPADCTRL_CFG2TMC_EMMC4_PAD_DRVDN_COMP as EMMC4_DOWN,
            GP_EMMC4_PAD_CFGPADCTRL_CFG2TMC_EMMC4_PAD_DRVUP_COMP as EMMC4_UP,
            GP_SDMMC1_PAD_CFGPADCTRL,
            GP_SDMMC1_PAD_CFGPADCTRL_CFG2TMC_SDMMC1_PAD_CAL_DRVDN as SDMMC1_DOWN,
            GP_SDMMC1_PAD_CFGPADCTRL_CFG2TMC_SDMMC1_PAD_CAL_DRVUP as SDMMC1_UP,
            GP_SDMMC2_PAD_CFGPADCTRL,
            GP_SDMMC2_PAD_CFGPADCTRL_CFG2TMC_SDMMC2_PAD_CAL_DRVDN as SDMMC2_DOWN,
            GP_SDMMC2_PAD_CFGPADCTRL_CFG2TMC_SDMMC2_PAD_CAL_DRVUP as SDMMC2_UP,
        };

        let (register, fields) = match (self, environment.soc()) {
            (Self::Sdmmc1, soc) => {
                let (down, up) = match (soc, bus_power) {
                    (Soc::Mariko, _) => (0x8, 0x8),
                    (Soc::Erista, BusPower::V1_8) => (0xF, 0xB),
                    (Soc::Erista, _) => (0xC, 0xC),
                };
                (
                    GP_SDMMC1_PAD_CFGPADCTRL,
                    SDMMC1_DOWN.value(down) | SDMMC1_UP.value(up),
                )
            }
            (Self::Sdmmc2, Soc::Mariko) => (
                GP_SDMMC2_PAD_CFGPADCTRL,
                SDMMC2_DOWN.value(0xA) | SDMMC2_UP.value(0xA),
            ),
            (Self::Sdmmc2, Soc::Erista) => (
                GP_EMMC2_PAD_CFGPADCTRL,
                EMMC2_DOWN.value(0x10) | EMMC2_UP.value(0x10),
            ),
            (Self::Sdmmc4, soc) => {
                let strength = match soc {
                    Soc::Mariko => 0xA,
                    Soc::Erista => 0x10,
                };
                (
                    GP_EMMC4_PAD_CFGPADCTRL,
                    EMMC4_DOWN.value(strength) | EMMC4_UP.value(strength),
                )
            }
        };
        modify(environment, register, fields);
    }
}

/// Changes the register and makes sure that the write took effect.
fn modify(environment: &impl Environment, register: Register<ApbMisc>, fields: FieldSet<ApbMisc>) {
    let registers = environment.registers(APB_MISC);
    registers.modify(register, fields);
    registers.read(register);
}
