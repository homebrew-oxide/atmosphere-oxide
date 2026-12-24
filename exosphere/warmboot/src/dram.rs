// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The settings of the memory and its controllers.

use ams_reg::Registers;
use ams_tegra::mc::{
    SecurityCarveoutCfg0AddressType, SecurityCarveoutCfg0LockMode, SecurityCarveoutCfg0ProtectMode,
};
use ams_tegra::{State, Switch, apb_misc, emc, mc};

use crate::{Devices, Platform};

/// The bits that protect the settings of the data bytes.
const DISABLE_CFG_BYTES: u32 = emc::PMACRO_CFG_PM_GLOBAL_0_DISABLE_CFG_BYTE0.mask()
    | emc::PMACRO_CFG_PM_GLOBAL_0_DISABLE_CFG_BYTE1.mask()
    | emc::PMACRO_CFG_PM_GLOBAL_0_DISABLE_CFG_BYTE2.mask()
    | emc::PMACRO_CFG_PM_GLOBAL_0_DISABLE_CFG_BYTE3.mask()
    | emc::PMACRO_CFG_PM_GLOBAL_0_DISABLE_CFG_BYTE4.mask()
    | emc::PMACRO_CFG_PM_GLOBAL_0_DISABLE_CFG_BYTE5.mask()
    | emc::PMACRO_CFG_PM_GLOBAL_0_DISABLE_CFG_BYTE6.mask()
    | emc::PMACRO_CFG_PM_GLOBAL_0_DISABLE_CFG_BYTE7.mask();

impl<P: Platform> Devices<'_, P> {
    /// Forces the accesses of the boot processor into an empty carveout, so that
    /// it can not use DRAM any more.
    #[doc(alias = "RestrictBpmpAccessToMainMemory")]
    pub(crate) fn block_dram_access(&self) {
        let controller = &self.memory_controller;
        controller.write(mc::SECURITY_CARVEOUT4_BOM, 0);
        controller.write(mc::SECURITY_CARVEOUT4_BOM_HI, 0);
        controller.write(mc::SECURITY_CARVEOUT4_SIZE_128KB, 1);
        for index in 0..5 {
            controller.write(mc::SECURITY_CARVEOUT4_CLIENT_ACCESS0.add(index * 4), 0);
        }
        let forced = [
            mc::CLIENT_ACCESS0_AVPCARM7R.value(Switch::Enable).bits(),
            mc::CLIENT_ACCESS1_AVPCARM7W.value(Switch::Enable).bits(),
            0,
            0,
            0,
        ];
        for (index, clients) in forced.into_iter().enumerate() {
            let register = mc::SECURITY_CARVEOUT4_CLIENT_FORCE_INTERNAL_ACCESS0.add(index * 4);
            controller.write(register, clients);
        }
        controller.write_fields(
            mc::SECURITY_CARVEOUT4_CFG0,
            mc::SECURITY_CARVEOUT_CFG0_PROTECT_MODE
                .value(SecurityCarveoutCfg0ProtectMode::TzSecure)
                | mc::SECURITY_CARVEOUT_CFG0_LOCK_MODE.value(SecurityCarveoutCfg0LockMode::Locked)
                | mc::SECURITY_CARVEOUT_CFG0_ADDRESS_TYPE
                    .value(SecurityCarveoutCfg0AddressType::UntranslatedOnly)
                | mc::SECURITY_CARVEOUT_CFG0_READ_ACCESS_LEVEL0.value(State::Enabled)
                | mc::SECURITY_CARVEOUT_CFG0_WRITE_ACCESS_LEVEL0.value(State::Enabled),
        );
    }

    #[doc(alias = "RestoreRamSvop")]
    pub(crate) fn restore_ram_svop(&self) {
        self.apb_misc.modify(
            apb_misc::GP_ASDBGREG,
            apb_misc::GP_ASDBGREG_CFG2TMC_RAM_SVOP_PDP.value(2),
        );
    }

    #[doc(alias = "ConfigureEmcPmacroTraining")]
    pub(crate) fn configure_training(&self) {
        let emc = &self.emc;
        emc.write(emc::PMACRO_CFG_PM_GLOBAL_0, DISABLE_CFG_BYTES);
        emc.write_fields(
            emc::PMACRO_TRAINING_CTRL_0,
            emc::PMACRO_TRAINING_CTRL_0_CH0_TRAINING_E_WRPTR.value(State::Enabled),
        );
        emc.write_fields(
            emc::PMACRO_TRAINING_CTRL_1,
            emc::PMACRO_TRAINING_CTRL_1_CH1_TRAINING_E_WRPTR.value(State::Enabled),
        );
        emc.write(emc::PMACRO_CFG_PM_GLOBAL_0, 0);
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::{Console, ICOSA};

    #[test]
    fn blocks_the_boot_processor() {
        let console = Console::new(ICOSA);
        let mut memory = console.sleep();
        console.devices(&mut memory).block_dram_access();
        let expected = [
            (0xCFC, 0),
            (0xD00, 0),
            (0xD04, 1),
            (0xD08, 0),
            (0xD0C, 0),
            (0xD10, 0),
            (0xD14, 0),
            (0xD18, 0),
            (0xD1C, 1 << 15),
            (0xD20, 1 << 18),
            (0xD24, 0),
            (0xD28, 0),
            (0xD2C, 0),
            (0xCF8, 0x8F),
        ];
        let expected = expected.map(|(register, value)| ("mc", register, value));
        assert_eq!(console.bus.take_writes(), expected);
    }

    #[test]
    fn prepares_the_memory_for_training() {
        let console = Console::new(ICOSA);
        let mut memory = console.sleep();
        let devices = console.devices(&mut memory);
        devices.restore_ram_svop();
        devices.configure_training();
        assert_eq!(
            console.bus.take_writes(),
            [
                ("apb", 0x810, 0x0200_0000),
                ("emc", 0xC30, 0x00FF_0000),
                ("emc", 0xCF8, 1 << 3),
                ("emc", 0xCFC, 1 << 3),
                ("emc", 0xC30, 0),
            ]
        );
    }
}
