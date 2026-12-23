// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The functions and the electrical state of the pads of the processor.
//!
//! The console sets them once when it starts. There is no service for them.

#![no_std]
#![deny(unsafe_code)]

mod pads;
mod tables;

use core::fmt;

use ams_reg::Registers;
use ams_smc::HardwareType;
use ams_tegra::pinmux::{
    AUX_DRV_TYPE, AUX_E_HSM, AUX_E_INPUT, AUX_E_IO_HV, AUX_E_LPDR, AUX_E_OD, AUX_E_SCHMT,
    AUX_IO_RESET, AUX_LOCK, AUX_PARK, AUX_PM, AUX_PREEMP, AUX_PUPD, AUX_TRISTATE, DRIVE_CZ_DRVDN,
    DRIVE_CZ_DRVUP, DRIVE_DRVDN, DRIVE_DRVUP, DRIVE_SLWF, DRIVE_SLWR, Pinmux,
};

use crate::pads::{DRIVE_PADS, PADS, Pad};
use crate::tables::{DrivePadConfig, PadConfig};

/// The bits of the options in the tables. They are not the bits of the registers.
#[doc(alias = "PinmuxOptBitMask")]
mod options {
    /// 0 to 3 are the functions of the pad.
    pub const FUNCTION: u32 = 0x7;
    pub const FUNCTION_UNUSED: u32 = 0x5;
    pub const PULL: u32 = 0x18;
    pub const PULL_SHIFT: u32 = 3;
    pub const DIRECTION: u32 = 0x60;
    pub const DIRECTION_OUTPUT: u32 = 0;
    pub const DIRECTION_INPUT: u32 = 0x20;
    pub const DIRECTION_BIDIRECTIONAL: u32 = 0x40;
    pub const LOCK: u32 = 0x80;
    pub const IO_RESET: u32 = 0x100;
    pub const HIGH_VOLTAGE: u32 = 0x200;
    pub const PARK: u32 = 0x400;
    pub const LOW_POWER_DRIVER: u32 = 0x800;
    pub const HIGH_SPEED_MODE: u32 = 0x1000;
    pub const SCHMITT_TRIGGER: u32 = 0x2000;
    pub const DRIVE_TYPE: u32 = 0xC000;
    pub const DRIVE_TYPE_SHIFT: u32 = 14;
    pub const PREEMPHASIS: u32 = 0x1_0000;
}

/// Options that have one bit in the register.
const FLAGS: [(u32, u32); 8] = [
    (options::LOCK, AUX_LOCK.mask()),
    (options::IO_RESET, AUX_IO_RESET.mask()),
    (options::PARK, AUX_PARK.mask()),
    (options::LOW_POWER_DRIVER, AUX_E_LPDR.mask()),
    (options::HIGH_SPEED_MODE, AUX_E_HSM.mask()),
    (options::HIGH_VOLTAGE, AUX_E_IO_HV.mask()),
    (options::SCHMITT_TRIGGER, AUX_E_SCHMT.mask()),
    (options::PREEMPHASIS, AUX_PREEMP.mask()),
];

/// The changed value of a register that does not have all fields.
struct PadValue {
    fields: u32,
    value: u32,
}

impl PadValue {
    /// Puts `bits` into the field, if the register has a part of it.
    #[doc(alias = "UpdateBits")]
    fn set(&mut self, field: u32, bits: u32) {
        if self.fields & field != 0 {
            self.value = self.value & !field | bits & field;
        }
    }

    fn set_flag(&mut self, field: u32, is_set: bool) {
        self.set(field, if is_set { field } else { 0 });
    }

    fn set_pull(&mut self, pull: u32) {
        self.set(AUX_PUPD.mask(), pull << AUX_PUPD.offset());
    }

    fn set_direction(&mut self, tristate: bool, input: bool, open_drain: bool) {
        self.set_flag(AUX_TRISTATE.mask(), tristate);
        self.set_flag(AUX_E_INPUT.mask(), input);
        self.set_flag(AUX_E_OD.mask(), open_drain);
    }
}

/// The driver for the pads.
pub struct Driver<R> {
    registers: R,
}

impl<R: Registers<Pinmux>> Driver<R> {
    /// Takes all pads out of the state they have while the console sleeps.
    #[doc(alias = "InitializePlatformPads")]
    pub fn new(registers: R) -> Self {
        for pad in &PADS {
            let value = registers.read(pad.register);
            registers.write(pad.register, value & !(pad.fields & AUX_PARK.mask()));
        }
        for pad in &DRIVE_PADS {
            registers.read(pad.register);
        }
        Self { registers }
    }

    /// Gives all pads the state that the console starts with.
    ///
    /// `log_port` is the number of the UART for messages, counted from zero. The pads of the
    /// second and third one are only set up if they are used for it.
    ///
    /// # Panics
    ///
    /// Panics if there is no configuration for the model.
    #[doc(alias = "SetInitialConfig")]
    pub fn set_initial_config(&self, hardware_type: HardwareType, log_port: u8) {
        let pads = match hardware_type {
            HardwareType::ICOSA => tables::ICOSA,
            HardwareType::HOAG => tables::HOAG,
            HardwareType::IOWA => tables::IOWA,
            HardwareType::CALCIO => tables::CALCIO,
            HardwareType::AULA => tables::AULA,
            _ => panic!("no pads for {hardware_type:?}"),
        };
        for config in pads {
            self.configure(config);
        }

        if hardware_type != HardwareType::ICOSA {
            for pad in [
                Pad::Sdmmc2Clk,
                Pad::Sdmmc2Cmd,
                Pad::Sdmmc2Dat0,
                Pad::Sdmmc2Dat1,
                Pad::Sdmmc2Dat2,
                Pad::Sdmmc2Dat3,
                Pad::Sdmmc2Dat4,
                Pad::Sdmmc2Dat5,
                Pad::Sdmmc2Dat6,
                Pad::Sdmmc2Dat7,
            ] {
                self.configure(&(pad, options::SCHMITT_TRIGGER, options::SCHMITT_TRIGGER));
            }
        }

        let (transmit, clear_to_send) = match log_port {
            1 => (Pad::Uart2Tx, Pad::Uart2Cts),
            2 => (Pad::Uart3Tx, Pad::Uart3Cts),
            _ => return,
        };
        let mask = options::FUNCTION | options::PULL | options::DIRECTION;
        self.configure(&(transmit, options::DIRECTION_OUTPUT, mask));
        self.configure(&(clear_to_send, options::DIRECTION_INPUT, mask));
    }

    /// Gives all pads the drive strength that the console starts with.
    ///
    /// # Panics
    ///
    /// Panics if there is no configuration for the model.
    #[doc(alias = "SetInitialDrivePadConfig")]
    pub fn set_initial_drive_pad_config(&self, hardware_type: HardwareType) {
        let pads = match hardware_type {
            HardwareType::HOAG => tables::DRIVE_PADS_HOAG,
            HardwareType::ICOSA
            | HardwareType::IOWA
            | HardwareType::CALCIO
            | HardwareType::AULA => tables::DRIVE_PADS,
            _ => panic!("no pads for {hardware_type:?}"),
        };
        for config in pads {
            self.configure_drive(config);
        }
    }

    #[doc(alias = "UpdateSinglePinmuxPad")]
    fn configure(&self, &(pad, config, mask): &PadConfig) {
        let info = &PADS[pad as usize];
        let mut pad = PadValue {
            fields: info.fields,
            value: self.registers.read(info.register),
        };
        if pad.value & AUX_LOCK.mask() != 0 {
            return;
        }

        if mask & options::FUNCTION != 0 {
            let function = match config & options::FUNCTION {
                function @ 0..=3 => function,
                options::FUNCTION_UNUSED => {
                    pad.set_pull(1);
                    pad.set_flag(AUX_TRISTATE.mask(), true);
                    pad.set_flag(AUX_E_INPUT.mask(), false);
                    info.safe_function
                }
                _ => info.safe_function,
            };
            pad.set(AUX_PM.mask(), function);
        }
        if mask & options::PULL != 0 {
            let pull = (config & options::PULL) >> options::PULL_SHIFT;
            if pull != 3 {
                pad.set_pull(pull);
            }
        }
        if mask & options::DIRECTION != 0 {
            match config & options::DIRECTION {
                options::DIRECTION_OUTPUT => pad.set_direction(false, false, false),
                options::DIRECTION_INPUT => pad.set_direction(true, true, false),
                options::DIRECTION_BIDIRECTIONAL => pad.set_direction(false, true, false),
                _ => pad.set_direction(false, true, true),
            }
        }
        for (option, field) in FLAGS {
            if mask & option != 0 {
                pad.set_flag(field, config & option != 0);
            }
        }
        if mask & options::DRIVE_TYPE != 0 {
            let drive_type = (config & options::DRIVE_TYPE) >> options::DRIVE_TYPE_SHIFT;
            pad.set(AUX_DRV_TYPE.mask(), drive_type << AUX_DRV_TYPE.offset());
        }
        self.registers.write(info.register, pad.value);
    }

    #[doc(alias = "UpdateSinglePinmuxDrivePad")]
    fn configure_drive(&self, &(pad, config, mask): &DrivePadConfig) {
        let info = &DRIVE_PADS[pad as usize];
        let mut pad = PadValue {
            fields: info.fields,
            value: self.registers.read(info.register),
        };
        for (field, wide_field) in [
            (DRIVE_DRVDN.mask(), DRIVE_CZ_DRVDN.mask()),
            (DRIVE_DRVUP.mask(), DRIVE_CZ_DRVUP.mask()),
        ] {
            if mask & field != 0 {
                let is_wide = info.fields & wide_field == wide_field;
                pad.set(if is_wide { wide_field } else { field }, config);
            }
        }
        // The bits for the rising edge stand for both edges in the mask.
        if mask & DRIVE_SLWR.mask() != 0 {
            pad.set(DRIVE_SLWR.mask(), config);
            pad.set(DRIVE_SLWF.mask(), config);
        }
        self.registers.write(info.register, pad.value);
    }
}

impl<R> fmt::Debug for Driver<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Driver").finish_non_exhaustive()
    }
}

#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod console {
    use ams_reg::Mmio;
    use ams_tegra::pinmux::Pinmux;

    use super::Driver;

    impl Driver<Mmio<Pinmux>> {
        /// Takes the pads of this console.
        #[doc(alias = "pinmux::driver::Initialize")]
        pub fn open() -> Self {
            // SAFETY: These are the registers of the pads, and pads do not access memory.
            Self::new(unsafe { ams_dd_user::map_registers(0x7000_0000) })
        }
    }
}
