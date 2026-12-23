// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_dd::DeviceCode;

macro_rules! devices {
    (
        named { $($name:ident $constant:ident = $number:literal, $code:literal;)+ }
        other_names { $($other:ident = $other_code:literal;)+ }
    ) => {
        /// The numbers that name devices in the service before 6.0.0.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u32)]
        #[doc(alias = "I2cDevice")]
        pub enum DeviceName {
            $($name = $number,)+
        }

        impl DeviceName {
            pub const fn from_raw(number: u32) -> Option<Self> {
                match number {
                    $($number => Some(Self::$name),)+
                    _ => None,
                }
            }

            #[doc(alias = "ConvertToDeviceCode")]
            pub const fn device_code(self) -> DeviceCode {
                match self {
                    $(Self::$name => device_code::$constant,)+
                }
            }

            /// `Tmp451` and `Nct72` have the same code, which is always taken for the first one.
            #[doc(alias = "ConvertToI2cDevice")]
            #[allow(unreachable_patterns)]
            pub const fn from_device_code(code: DeviceCode) -> Option<Self> {
                match code.value() {
                    $($code => Some(Self::$name),)+
                    _ => None,
                }
            }
        }

        /// The device codes of all devices and buses.
        pub mod device_code {
            use ams_dd::DeviceCode;

            $(pub const $constant: DeviceCode = DeviceCode::new($code);)+
            $(pub const $other: DeviceCode = DeviceCode::new($other_code);)+
        }
    };
}

devices! {
    named {
        ClassicController CLASSIC_CONTROLLER = 0, 0x3500_00C9;
        Ftm3bd56 FTM3BD56 = 1, 0x3500_0033;
        Tmp451 TMP451 = 2, 0x3E00_0001;
        Alc5639 ALC5639 = 4, 0x3300_0001;
        Max77620Rtc MAX77620_RTC = 5, 0x3B00_0001;
        Max77620Pmic MAX77620_PMIC = 6, 0x3A00_0001;
        Max77621Cpu MAX77621_CPU = 7, 0x3A00_0003;
        Max77621Gpu MAX77621_GPU = 8, 0x3A00_0004;
        Bq24193 BQ24193 = 9, 0x3900_0001;
        Max17050 MAX17050 = 10, 0x3900_0033;
        Bm92t30mwv BM92T30MWV = 11, 0x0400_00C9;
        Ina226Vdd15v0Hb INA226_VDD_15V0_HB = 12, 0x3F00_0401;
        Ina226VsysCpuDs INA226_VSYS_CPU_DS = 13, 0x3F00_0001;
        Ina226VsysGpuDs INA226_VSYS_GPU_DS = 14, 0x3F00_0002;
        Ina226VsysDdrDs INA226_VSYS_DDR_DS = 15, 0x3F00_0003;
        Ina226VsysAp INA226_VSYS_AP = 16, 0x3F00_0402;
        Ina226VsysBlDs INA226_VSYS_BL_DS = 17, 0x3F00_0403;
        Bh1730 BH1730 = 18, 0x3500_0047;
        Ina226VsysCore INA226_VSYS_CORE = 19, 0x3F00_0404;
        Ina226Soc1V8 INA226_SOC_1V8 = 20, 0x3F00_0405;
        Ina226Lpddr1V8 INA226_LPDDR_1V8 = 21, 0x3F00_0406;
        Ina226Reg1V32 INA226_REG_1V32 = 22, 0x3F00_0407;
        Ina226Vdd3V3Sys INA226_VDD_3V3_SYS = 23, 0x3F00_0408;
        HdmiDdc HDMI_DDC = 24, 0x3400_0001;
        HdmiScdc HDMI_SCDC = 25, 0x3400_0002;
        HdmiHdcp HDMI_HDCP = 26, 0x3400_0003;
        Fan53528 FAN53528 = 27, 0x3A00_0005;
        Max77812_3 MAX77812_3 = 28, 0x3A00_0002;
        Max77812_2 MAX77812_2 = 29, 0x3A00_0006;
        Ina226VddDdr0V6 INA226_VDD_DDR_0V6 = 30, 0x3F00_0409;
        HoagNfcIc HOAG_NFC_IC = 31, 0x3600_0001;
        PmicUnknownAula4_18 PMIC_UNKNOWN_AULA_4_18 = 32, 0x3A00_0007;
        Nct72 NCT72 = 3, 0x3E00_0001;
    }
    other_names {
        INA226_VDD_CPU_AP = 0x3F00_0001;
        INA226_VDD_GPU_AP = 0x3F00_0002;
        INA226_VDD_DDR_1V1_PMI = 0x3F00_0003;
        INA226_VDD_CORE_AP = 0x3F00_0404;
        INA226_VDD_SOC_1V8 = 0x3F00_0405;
        INA226_VDD_1V8 = 0x3F00_0406;
        I2C1 = 0x0200_0001;
        I2C2 = 0x0200_0002;
        I2C3 = 0x0200_0003;
        I2C4 = 0x0200_0004;
        I2C5 = 0x0200_0005;
        I2C6 = 0x0200_0006;
    }
}

/// Other names of the same numbers.
impl DeviceName {
    pub const INA226_VDD_CPU_AP: Self = Self::Ina226VsysCpuDs;
    pub const INA226_VDD_GPU_AP: Self = Self::Ina226VsysGpuDs;
    pub const INA226_VDD_DDR_1V1_PMIC: Self = Self::Ina226VsysDdrDs;
    pub const INA226_VDD_CORE_AP: Self = Self::Ina226VsysCore;
    pub const INA226_VDD_SOC_1V8: Self = Self::Ina226Soc1V8;
    pub const INA226_VDD_1V8: Self = Self::Ina226Lpddr1V8;
}

/// The numbers of the buses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
#[doc(alias = "I2cBus")]
pub enum BusName {
    I2c1 = 0,
    I2c2 = 1,
    I2c3 = 2,
    I2c4 = 3,
    I2c5 = 4,
    I2c6 = 5,
}

impl BusName {
    #[doc(alias = "ConvertToDeviceCode")]
    pub const fn device_code(self) -> DeviceCode {
        match self {
            Self::I2c1 => device_code::I2C1,
            Self::I2c2 => device_code::I2C2,
            Self::I2c3 => device_code::I2C3,
            Self::I2c4 => device_code::I2C4,
            Self::I2c5 => device_code::I2C5,
            Self::I2c6 => device_code::I2C6,
        }
    }

    #[doc(alias = "ConvertToI2cBus")]
    pub const fn from_device_code(code: DeviceCode) -> Option<Self> {
        match code {
            device_code::I2C1 => Some(Self::I2c1),
            device_code::I2C2 => Some(Self::I2c2),
            device_code::I2C3 => Some(Self::I2c3),
            device_code::I2C4 => Some(Self::I2c4),
            device_code::I2C5 => Some(Self::I2c5),
            device_code::I2C6 => Some(Self::I2c6),
            _ => None,
        }
    }
}

/// Returns whether a device is on the bus of the voltage regulators, which has a service of its own.
#[doc(alias = "IsPowerBusDeviceCode")]
pub const fn is_power_bus_device(code: DeviceCode) -> bool {
    matches!(
        code,
        device_code::MAX77620_PMIC
            | device_code::MAX77812_3
            | device_code::MAX77621_CPU
            | device_code::MAX77621_GPU
            | device_code::FAN53528
            | device_code::MAX77812_2
            | device_code::MAX77620_RTC
    )
}
