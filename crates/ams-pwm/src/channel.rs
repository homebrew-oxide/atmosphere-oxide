// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_dd::DeviceCode;
use ams_results::Result;
use ams_util::TimeSpan;

/// The numbers that name channels in the service before 6.0.0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ChannelName {
    Invalid = 0,
    CpuFan = 1,
    LcdBacklight = 2,
    BlinkLed = 3,
}

impl ChannelName {
    pub const fn from_raw(number: u32) -> Option<Self> {
        match number {
            0 => Some(Self::Invalid),
            1 => Some(Self::CpuFan),
            2 => Some(Self::LcdBacklight),
            3 => Some(Self::BlinkLed),
            _ => None,
        }
    }

    /// Returns `None` for [`Self::Invalid`].
    #[doc(alias = "ConvertToDeviceCode")]
    pub const fn device_code(self) -> Option<DeviceCode> {
        match self {
            Self::Invalid => None,
            Self::CpuFan => Some(device_code::CPU_FAN),
            Self::LcdBacklight => Some(device_code::LCD_BACKLIGHT),
            Self::BlinkLed => Some(device_code::BLINK_LED),
        }
    }

    #[doc(alias = "ConvertToChannelName")]
    pub fn from_device_code(code: DeviceCode) -> Option<Self> {
        [Self::CpuFan, Self::LcdBacklight, Self::BlinkLed]
            .into_iter()
            .find(|name| name.device_code() == Some(code))
    }
}

/// The device codes of the channels.
pub mod device_code {
    use ams_dd::DeviceCode;

    #[doc(alias = "DeviceCode_CpuFan")]
    pub const CPU_FAN: DeviceCode = DeviceCode::new(0x3D00_0001);
    #[doc(alias = "DeviceCode_LcdBacklight")]
    pub const LCD_BACKLIGHT: DeviceCode = DeviceCode::new(0x3400_003D);
    /// The driver does not have this one.
    #[doc(alias = "DeviceCode_BlinkLed")]
    pub const BLINK_LED: DeviceCode = DeviceCode::new(0x3500_0065);
}

/// An open channel, no matter if it belongs to the driver in this process or to the service.
///
/// The setters fail with [`INVALID_ARGUMENT`](ams_results::pwm::INVALID_ARGUMENT) if the controller
/// cannot do that.
pub trait Channel {
    /// Returns how long one pulse and the pause after it take together.
    #[doc(alias = "GetPeriod")]
    fn period(&self) -> Result<TimeSpan>;

    /// Sets the period to the closest one that the controller has. It has to be longer than zero and
    /// at most two seconds.
    #[doc(alias = "SetPeriod")]
    fn set_period(&self, period: TimeSpan) -> Result;

    /// Returns the length of the pulse in 256ths of the period.
    #[doc(alias = "GetDuty")]
    fn duty(&self) -> Result<i32>;

    #[doc(alias = "SetDuty")]
    fn set_duty(&self, duty: i32) -> Result;

    #[doc(alias = "GetEnabled")]
    fn is_enabled(&self) -> Result<bool>;

    #[doc(alias = "SetEnabled")]
    fn set_enabled(&self, is_enabled: bool) -> Result;

    /// Returns the length of the pulse in percent of the period.
    #[doc(alias = "GetScale")]
    fn scale(&self) -> Result<f64>;

    #[doc(alias = "SetScale")]
    fn set_scale(&self, percent: f64) -> Result;
}
