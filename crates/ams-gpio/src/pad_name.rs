// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_dd::DeviceCode;

macro_rules! pads {
    (
        named { $($(#[$meta:meta])* $name:ident $constant:ident = $number:literal, $code:literal;)+ }
        unnamed { $($other:ident = $other_code:literal;)+ }
    ) => {
        /// The numbers that name pads in the service before 7.0.0.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u32)]
        #[doc(alias = "GpioPadName")]
        pub enum PadName {
            $($(#[$meta])* $name = $number,)+
        }

        impl PadName {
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

            /// If two names have the same code, only the newer one is returned.
            #[doc(alias = "ConvertToGpioPadName")]
            #[allow(unreachable_patterns)]
            pub const fn from_device_code(code: DeviceCode) -> Option<Self> {
                match code.value() {
                    $($code => Some(Self::$name),)+
                    _ => None,
                }
            }
        }

        /// The device codes of all pads.
        pub mod device_code {
            use ams_dd::DeviceCode;

            $($(#[$meta])* pub const $constant: DeviceCode = DeviceCode::new($code);)+
            $(pub const $other: DeviceCode = DeviceCode::new($other_code);)+
        }
    };
}

pads! {
    named {
        CodecLdoEnTemp CODEC_LDO_EN_TEMP = 1, 0x3300_0002;
        PowSdEn POW_SD_EN = 2, 0x3C00_0001;
        BtRst BT_RST = 3, 0x3700_0002;
        RamCode3 RAM_CODE3 = 4, 0xC900_0402;
        GameCardReset GAME_CARD_RESET = 5, 0x3C00_0402;
        CodecAlert CODEC_ALERT = 6, 0x3300_0003;
        PowGc POW_GC = 7, 0x3C00_0401;
        DebugControllerDet DEBUG_CONTROLLER_DET = 8, 0x3500_00CA;
        BattChgStatus BATT_CHG_STATUS = 9, 0x3900_0407;
        BattChgEnableN BATT_CHG_ENABLE_N = 10, 0x3900_0003;
        FanTach FAN_TACH = 11, 0x3D00_0002;
        ExtconDetS EXTCON_DET_S = 12, 0x3500_040B;
        Vdd50AEn VDD50_A_EN = 13, 0x3900_0401;
        SdevCoaxSel1 SDEV_COAX_SEL1 = 14, 0xCA00_0406;
        GameCardCd GAME_CARD_CD = 15, 0x3C00_0403;
        ProdType0 PROD_TYPE0 = 16, 0xC900_040B;
        ProdType1 PROD_TYPE1 = 17, 0xC900_040C;
        ProdType2 PROD_TYPE2 = 18, 0xC900_040D;
        ProdType3 PROD_TYPE3 = 19, 0xC900_040E;
        TempAlert TEMP_ALERT = 20, 0x3E00_0002;
        CodecHpDetIrq CODEC_HP_DET_IRQ = 21, 0x3300_0004;
        MotionInt MOTION_INT = 22, 0x3500_0041;
        TpIrq TP_IRQ = 23, 0x3500_0036;
        ButtonSleep2 BUTTON_SLEEP2 = 24, 0x3500_0001;
        ButtonVolUp BUTTON_VOL_UP = 25, 0x3500_0002;
        ButtonVolDn BUTTON_VOL_DN = 26, 0x3500_0003;
        BattMgicIrq BATT_MGIC_IRQ = 27, 0x3900_0034;
        RecoveryKey RECOVERY_KEY = 28, 0x3500_0004;
        PowLcdBlEn POW_LCD_BL_EN = 29, 0x3400_003E;
        LcdReset LCD_RESET = 30, 0x3400_0033;
        PdVconnEn PD_VCONN_EN = 31, 0x0400_00CC;
        PdRstN PD_RST_N = 32, 0x0400_00CA;
        Bq24190Irq BQ24190_IRQ = 33, 0x3900_0002;
        SdevCoaxSel0 SDEV_COAX_SEL0 = 34, 0xCA00_0405;
        SdWp SD_WP = 35, 0x3C00_0003;
        TpReset TP_RESET = 36, 0x3500_0035;
        BtGpio2 BT_GPIO2 = 37, 0x3700_0401;
        BtGpio3 BT_GPIO3 = 38, 0x3700_0402;
        BtGpio4 BT_GPIO4 = 39, 0x3700_0403;
        CradleIrq CRADLE_IRQ = 40, 0x0400_00CB;
        Max77621GpuInt MAX77621_GPU_INT = 42, 0x3E00_0004;
        ExtconChgU EXTCON_CHG_U = 43, 0x3500_0402;
        ExtconChgS EXTCON_CHG_S = 44, 0x3500_040C;
        WifiRfDisable WIFI_RF_DISABLE = 45, 0x3800_0003;
        WifiReset WIFI_RESET = 46, 0x3800_0002;
        ApWakeBt AP_WAKE_BT = 47, 0x3700_0003;
        BtWakeAp BT_WAKE_AP = 48, 0x3700_0004;
        BtGpio5 BT_GPIO5 = 49, 0x3700_0404;
        PowLcdVddPEn POW_LCD_VDD_P_EN = 50, 0x3400_0034;
        PowLcdVddNEn POW_LCD_VDD_N_EN = 51, 0x3400_0035;
        ExtconDetU EXTCON_DET_U = 52, 0x3500_0401;
        RamCode2 RAM_CODE2 = 53, 0xC900_0401;
        Vdd50BEn VDD50_B_EN = 54, 0x3900_0402;
        WifiWakeHost WIFI_WAKE_HOST = 55, 0x3800_0004;
        SdCd SD_CD = 56, 0x3C00_0002;
        OtgFet1ForSdev OTG_FET1_FOR_SDEV = 57, 0x3900_0404;
        OtgFet2ForSdev OTG_FET2_FOR_SDEV = 58, 0x3900_0405;
        ExtConWakeU EXT_CON_WAKE_U = 59, 0x3500_0403;
        ExtConWakeS EXT_CON_WAKE_S = 60, 0x3500_040D;
        PmuIrq PMU_IRQ = 61, 0x3900_0406;
        ExtUart2Cts EXT_UART2_CTS = 62, 0x3500_0404;
        ExtUart3Cts EXT_UART3_CTS = 63, 0x3500_040E;
        #[doc(alias = "5VStepDownEn")]
        V5StepDownEn V5_STEP_DOWN_EN = 64, 0x3900_0408;
        UsbSwitchB2Oc USB_SWITCH_B2_OC = 65, 0x0400_0401;
        #[doc(alias = "5VStepDownPg")]
        V5StepDownPg V5_STEP_DOWN_PG = 66, 0x3900_0409;
        UsbSwitchAEn USB_SWITCH_A_EN = 67, 0x0400_0402;
        UsbSwitchAFlag USB_SWITCH_A_FLAG = 68, 0x0400_0403;
        UsbSwitchB3Oc USB_SWITCH_B3_OC = 69, 0x0400_0404;
        UsbSwitchB3En USB_SWITCH_B3_EN = 70, 0x0400_0405;
        UsbSwitchB2En USB_SWITCH_B2_EN = 71, 0x0400_0406;
        Hdmi5VEn HDMI5_V_EN = 72, 0x3400_0004;
        UsbSwitchB1En USB_SWITCH_B1_EN = 73, 0x0400_0407;
        HdmiPdTrEn HDMI_PD_TR_EN = 74, 0x3400_0005;
        FanEn FAN_EN = 75, 0x3D00_0003;
        UsbSwitchB1Oc USB_SWITCH_B1_OC = 76, 0x0400_0408;
        PwmFan PWM_FAN = 77, 0x3D00_0001;
        HdmiHpd HDMI_HPD = 78, 0x3400_0006;
        Max77812Irq MAX77812_IRQ = 79, 0x3E00_0003;
        Debug0 DEBUG0 = 80, 0xCA00_0001;
        Debug1 DEBUG1 = 81, 0xCA00_0002;
        Debug2 DEBUG2 = 82, 0xCA00_0003;
        Debug3 DEBUG3 = 83, 0xCA00_0004;
        NfcIrq NFC_IRQ = 84, 0x3600_0004;
        NfcRst NFC_RST = 85, 0x3600_0003;
        McuIrq MCU_IRQ = 86, 0x3500_0415;
        McuBoot MCU_BOOT = 87, 0x3500_0416;
        McuRst MCU_RST = 88, 0x3500_0417;
        Vdd5V3En VDD5_V3_EN = 89, 0x3900_0403;
        McuPor MCU_POR = 90, 0x3500_0418;
        LcdGpio1 LCD_GPIO1 = 91, 0x3500_0005;
        NfcEn NFC_EN = 92, 0x3600_0002;
        PowVcpuInt POW_VCPU_INT = 41, 0x3E00_0003;
    }
    unnamed {
        EXT_UART2_RTS = 0x3500_0406;
        EXT_UART3_RTS = 0x3500_0410;
        GPIO_PORT_C7 = 0x3500_041B;
        GPIO_PORT_D0 = 0x3500_041C;
        GPIO_PORT_C5 = 0x3500_041D;
        GPIO_PORT_C6 = 0x3500_041E;
        GPIO_PORT_Y7 = 0x3500_0065;
        GPIO_PORT_F1 = 0x0400_0409;
        GPIO_PORT_H0 = 0x3400_0401;
        GPIO_PORT_I6 = 0x3700_0405;
    }
}
