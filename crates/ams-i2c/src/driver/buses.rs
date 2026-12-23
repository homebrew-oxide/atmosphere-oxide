// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_dd::{DeviceCode, PhysicalAddress};

use crate::SpeedMode;
use crate::device_code::*;

/// A device on a bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "I2cDeviceDefinition")]
#[doc(alias = "I2cDeviceProperty")]
pub struct DeviceInfo {
    pub device_code: DeviceCode,
    /// The address on the bus, with seven bits.
    #[doc(alias = "slave_address")]
    pub address: u8,
}

/// A controller with a bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "I2cBusDefinition")]
pub struct BusInfo {
    pub device_code: DeviceCode,
    pub registers: PhysicalAddress,
    pub speed_mode: SpeedMode,
    pub interrupt: i32,
    pub devices: &'static [DeviceInfo],
}

const fn device(device_code: DeviceCode, address: u8) -> DeviceInfo {
    DeviceInfo {
        device_code,
        address,
    }
}

/// All buses that the driver knows.
#[doc(alias = "I2cBusList")]
pub static BUSES: [BusInfo; 5] = [
    BusInfo {
        device_code: I2C1,
        registers: 0x7000_C000,
        speed_mode: SpeedMode::Standard,
        interrupt: 70,
        devices: &[
            device(CLASSIC_CONTROLLER, 0x52),
            device(NCT72, 0x4C),
            device(ALC5639, 0x1C),
            device(BQ24193, 0x6B),
            device(MAX17050, 0x36),
            device(BM92T30MWV, 0x18),
        ],
    },
    BusInfo {
        device_code: I2C2,
        registers: 0x7000_C400,
        speed_mode: SpeedMode::Fast,
        interrupt: 116,
        devices: &[
            device(INA226_VDD_15V0_HB, 0x40),
            device(INA226_VSYS_CPU_DS, 0x41),
            device(INA226_VSYS_GPU_DS, 0x44),
            device(INA226_VSYS_DDR_DS, 0x45),
            device(INA226_VSYS_AP, 0x46),
            device(INA226_VSYS_BL_DS, 0x47),
            device(BH1730, 0x29),
            device(INA226_VSYS_CORE, 0x48),
            device(INA226_SOC_1V8, 0x49),
            device(INA226_LPDDR_1V8, 0x4A),
            device(INA226_REG_1V32, 0x4B),
            device(INA226_VDD_3V3_SYS, 0x4D),
            device(INA226_VDD_DDR_0V6, 0x4E),
            device(HOAG_NFC_IC, 0x08),
        ],
    },
    BusInfo {
        device_code: I2C3,
        registers: 0x7000_C500,
        speed_mode: SpeedMode::Fast,
        interrupt: 124,
        devices: &[device(FTM3BD56, 0x49)],
    },
    BusInfo {
        device_code: I2C4,
        registers: 0x7000_C700,
        speed_mode: SpeedMode::Standard,
        interrupt: 152,
        devices: &[
            device(HDMI_DDC, 0x50),
            device(HDMI_SCDC, 0x54),
            device(HDMI_HDCP, 0x3A),
        ],
    },
    BusInfo {
        device_code: I2C5,
        registers: 0x7000_D000,
        speed_mode: SpeedMode::Fast,
        interrupt: 85,
        devices: &[
            device(MAX77620_RTC, 0x68),
            device(MAX77620_PMIC, 0x3C),
            device(MAX77621_CPU, 0x1B),
            device(MAX77621_GPU, 0x1C),
            device(FAN53528, 0x52),
            device(MAX77812_3, 0x31),
            device(MAX77812_2, 0x33),
            device(PMIC_UNKNOWN_AULA_4_18, 0x18),
        ],
    },
];
