// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_dd::DeviceCode;
use ams_tegra::gpio::{Pin, Port};
use ams_wec::WakeEvent;

use crate::device_code::*;

/// Where a pad is on this board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "PadMapCombination")]
#[doc(alias = "TegraPad")]
pub struct PadInfo {
    pub device_code: DeviceCode,
    /// One pad is only a wake event.
    pub pin: Option<Pin>,
    pub wake_event: Option<WakeEvent>,
}

const fn pad(device_code: DeviceCode, pin: Option<Pin>, wake_event: Option<WakeEvent>) -> PadInfo {
    PadInfo {
        device_code,
        pin,
        wake_event,
    }
}

const fn pin(port: Port, index: u32) -> Option<Pin> {
    Some(Pin::new(port, index))
}

/// All pads that the driver knows.
#[doc(alias = "PadMapCombinationList")]
#[rustfmt::skip]
pub static PADS: [PadInfo; 91] = [
    pad(CODEC_LDO_EN_TEMP, pin(Port::Z, 4), None),
    pad(POW_SD_EN, pin(Port::E, 4), None),
    pad(BT_RST, pin(Port::H, 4), None),
    pad(RAM_CODE3, pin(Port::Bb, 2), None),
    pad(GAME_CARD_RESET, pin(Port::Bb, 3), None),
    pad(CODEC_ALERT, pin(Port::Bb, 4), None),
    pad(POW_GC, pin(Port::E, 5), None),
    pad(DEBUG_CONTROLLER_DET, pin(Port::S, 0), None),
    pad(BATT_CHG_STATUS, pin(Port::S, 1), None),
    pad(BATT_CHG_ENABLE_N, pin(Port::S, 6), None),
    pad(FAN_TACH, pin(Port::S, 7), None),
    pad(VDD50_A_EN, pin(Port::A, 5), None),
    pad(SDEV_COAX_SEL1, pin(Port::P, 0), None),
    pad(PROD_TYPE0, pin(Port::P, 5), None),
    pad(PROD_TYPE1, pin(Port::P, 4), None),
    pad(PROD_TYPE2, pin(Port::P, 3), None),
    pad(PROD_TYPE3, pin(Port::P, 2), None),
    pad(TEMP_ALERT, pin(Port::X, 4), None),
    pad(CODEC_HP_DET_IRQ, pin(Port::V, 6), None),
    pad(MOTION_INT, pin(Port::X, 2), None),
    pad(TP_IRQ, pin(Port::X, 1), None),
    pad(BUTTON_SLEEP2, pin(Port::X, 5), None),
    pad(BUTTON_VOL_UP, pin(Port::X, 6), None),
    pad(BUTTON_VOL_DN, pin(Port::X, 7), None),
    pad(RECOVERY_KEY, pin(Port::Y, 1), None),
    pad(POW_LCD_BL_EN, pin(Port::V, 1), None),
    pad(LCD_RESET, pin(Port::V, 2), None),
    pad(PD_VCONN_EN, pin(Port::K, 5), None),
    pad(PD_RST_N, pin(Port::V, 5), None),
    pad(SDEV_COAX_SEL0, pin(Port::Z, 2), None),
    pad(SD_WP, pin(Port::Z, 3), None),
    pad(TP_RESET, pin(Port::J, 7), None),
    pad(BT_GPIO2, pin(Port::K, 0), None),
    pad(BT_GPIO3, pin(Port::K, 1), None),
    pad(BT_GPIO4, pin(Port::K, 2), None),
    pad(POW_VCPU_INT, pin(Port::K, 6), None),
    pad(MAX77621_GPU_INT, pin(Port::K, 7), None),
    pad(EXTCON_CHG_U, pin(Port::K, 3), None),
    pad(EXTCON_CHG_S, pin(Port::Cc, 3), None),
    pad(WIFI_RF_DISABLE, pin(Port::H, 0), None),
    pad(WIFI_RESET, pin(Port::H, 1), None),
    pad(AP_WAKE_BT, pin(Port::H, 3), None),
    pad(BT_GPIO5, pin(Port::H, 7), None),
    pad(POW_LCD_VDD_P_EN, pin(Port::I, 0), None),
    pad(POW_LCD_VDD_N_EN, pin(Port::I, 1), None),
    pad(RAM_CODE2, pin(Port::Cc, 2), None),
    pad(VDD50_B_EN, pin(Port::Cc, 4), None),
    pad(OTG_FET1_FOR_SDEV, pin(Port::J, 5), None),
    pad(OTG_FET2_FOR_SDEV, pin(Port::L, 0), None),
    pad(EXT_CON_WAKE_U, pin(Port::H, 6), None),
    pad(EXT_CON_WAKE_S, pin(Port::E, 6), None),
    pad(EXT_UART2_RTS, pin(Port::G, 2), None),
    pad(EXT_UART3_RTS, pin(Port::D, 3), None),
    pad(DEBUG0, pin(Port::E, 0), None),
    pad(DEBUG1, pin(Port::E, 1), None),
    pad(DEBUG2, pin(Port::E, 2), None),
    pad(DEBUG3, pin(Port::E, 3), None),
    pad(NFC_IRQ, pin(Port::J, 4), None),
    pad(NFC_RST, pin(Port::K, 7), None),
    pad(MCU_IRQ, pin(Port::E, 7), Some(WakeEvent::McuIrq)),
    pad(MCU_BOOT, pin(Port::T, 0), None),
    pad(MCU_RST, pin(Port::T, 1), None),
    pad(VDD5_V3_EN, pin(Port::X, 3), None),
    pad(MCU_POR, pin(Port::Cc, 5), None),
    pad(NFC_EN, pin(Port::J, 6), None),
    pad(GPIO_PORT_C7, pin(Port::C, 7), None),
    pad(GPIO_PORT_D0, pin(Port::D, 0), None),
    pad(GPIO_PORT_C5, pin(Port::C, 5), None),
    pad(GPIO_PORT_C6, pin(Port::C, 6), None),
    pad(GPIO_PORT_Y7, pin(Port::Y, 5), None),
    pad(HDMI5_V_EN, pin(Port::C, 0), None),
    pad(USB_SWITCH_B1_EN, pin(Port::C, 1), None),
    pad(HDMI_PD_TR_EN, pin(Port::C, 2), None),
    pad(USB_SWITCH_B1_OC, pin(Port::Cc, 6), None),
    pad(HDMI_HPD, pin(Port::Cc, 1), None),
    pad(GPIO_PORT_F1, pin(Port::F, 1), None),
    pad(GPIO_PORT_H0, pin(Port::H, 0), None),
    pad(GPIO_PORT_I6, pin(Port::I, 6), None),
    pad(EXTCON_DET_S, pin(Port::E, 6), Some(WakeEvent::ExtconDetS)),
    pad(GAME_CARD_CD, pin(Port::S, 3), Some(WakeEvent::CamI2cSda)),
    pad(BATT_MGIC_IRQ, pin(Port::Y, 0), Some(WakeEvent::ButtonSlideSw)),
    pad(BQ24190_IRQ, pin(Port::Z, 0), Some(WakeEvent::Bq24190Irq)),
    pad(CRADLE_IRQ, pin(Port::K, 4), Some(WakeEvent::CradleIrq)),
    pad(BT_WAKE_AP, pin(Port::H, 5), Some(WakeEvent::BtWakeAp)),
    pad(EXTCON_DET_U, pin(Port::H, 6), Some(WakeEvent::ExtconDetU)),
    pad(WIFI_WAKE_HOST, pin(Port::H, 2), Some(WakeEvent::WifiWakeAp)),
    pad(SD_CD, pin(Port::Z, 1), Some(WakeEvent::SdCd)),
    pad(EXT_UART2_CTS, pin(Port::G, 3), Some(WakeEvent::Uart2Cts)),
    pad(EXT_UART3_CTS, pin(Port::D, 4), Some(WakeEvent::Uart3Cts)),
    pad(LCD_GPIO1, pin(Port::V, 3), Some(WakeEvent::LcdGpio1)),
    pad(PMU_IRQ, None, Some(WakeEvent::PwrIntN)),
];
