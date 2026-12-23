// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The pads of the processor, with the fields that their registers have.

use ams_reg::Register;
use ams_tegra::pinmux::Pinmux;

macro_rules! pads {
    ($($name:ident = $offset:literal, $fields:literal, $safe_function:literal;)+) => {
        /// A pad with a function, pull resistors and a direction.
        #[derive(Clone, Copy, Debug)]
        #[doc(alias = "PinmuxPadIndex")]
        pub enum Pad {
            $($name,)+
        }

        #[doc(alias = "PinmuxPadCharacters")]
        pub static PADS: [PadInfo; [$(Pad::$name),+].len()] = [
            $(PadInfo {
                register: Register::new($offset),
                fields: $fields,
                safe_function: $safe_function,
            },)+
        ];
    };
}

macro_rules! drive_pads {
    ($($name:ident = $offset:literal, $fields:literal;)+) => {
        /// A pad with a drive strength.
        #[derive(Clone, Copy, Debug)]
        #[doc(alias = "PinmuxDrivePadIndex")]
        pub enum DrivePad {
            $($name,)+
        }

        #[doc(alias = "PinmuxDrivePadCharacters")]
        pub static DRIVE_PADS: [DrivePadInfo; [$(DrivePad::$name),+].len()] = [
            $(DrivePadInfo {
                register: Register::new($offset),
                fields: $fields,
            },)+
        ];
    };
}

#[doc(alias = "PinmuxPadCharacter")]
pub struct PadInfo {
    pub register: Register<Pinmux>,
    /// The bits that the register has.
    pub fields: u32,
    /// The function that does nothing while the pad is not used.
    pub safe_function: u32,
}

#[doc(alias = "PinmuxDrivePadCharacter")]
pub struct DrivePadInfo {
    pub register: Register<Pinmux>,
    /// The bits that the register has.
    pub fields: u32,
}

pads! {
    Sdmmc1Clk = 0x3000, 0x0000_72FF, 1;
    Sdmmc1Cmd = 0x3004, 0x0000_72FF, 2;
    Sdmmc1Dat3 = 0x3008, 0x0000_72FF, 2;
    Sdmmc1Dat2 = 0x300C, 0x0000_72FF, 2;
    Sdmmc1Dat1 = 0x3010, 0x0000_72FF, 2;
    Sdmmc1Dat0 = 0x3014, 0x0000_72FF, 1;
    Sdmmc3Clk = 0x301C, 0x0000_72FF, 1;
    Sdmmc3Cmd = 0x3020, 0x0000_72FF, 1;
    Sdmmc3Dat0 = 0x3024, 0x0000_72FF, 1;
    Sdmmc3Dat1 = 0x3028, 0x0000_72FF, 1;
    Sdmmc3Dat2 = 0x302C, 0x0000_72FF, 1;
    Sdmmc3Dat3 = 0x3030, 0x0000_72FF, 1;
    PexL0RstN = 0x3038, 0x0000_1DFF, 1;
    PexL0ClkreqN = 0x303C, 0x0000_1DFF, 1;
    PexWakeN = 0x3040, 0x0000_1DFF, 1;
    PexL1RstN = 0x3044, 0x0000_1DFF, 1;
    PexL1ClkreqN = 0x3048, 0x0000_1DFF, 1;
    SataLedActive = 0x304C, 0x0000_19FF, 1;
    Spi1Mosi = 0x3050, 0x0001_F2FF, 1;
    Spi1Miso = 0x3054, 0x0001_F2FF, 1;
    Spi1Sck = 0x3058, 0x0001_F2FF, 1;
    Spi1Cs0 = 0x305C, 0x0001_F2FF, 1;
    Spi1Cs1 = 0x3060, 0x0001_F2FF, 1;
    Spi2Mosi = 0x3064, 0x0000_72FF, 2;
    Spi2Miso = 0x3068, 0x0000_72FF, 2;
    Spi2Sck = 0x306C, 0x0000_72FF, 2;
    Spi2Cs0 = 0x3070, 0x0000_72FF, 2;
    Spi2Cs1 = 0x3074, 0x0000_72FF, 1;
    Spi4Mosi = 0x3078, 0x0001_F2FF, 1;
    Spi4Miso = 0x307C, 0x0001_F2FF, 1;
    Spi4Sck = 0x3080, 0x0001_F2FF, 1;
    Spi4Cs0 = 0x3084, 0x0001_F2FF, 1;
    QspiSck = 0x3088, 0x0000_72FF, 1;
    QspiCsN = 0x308C, 0x0000_72FF, 1;
    QspiIo0 = 0x3090, 0x0000_72FF, 1;
    QspiIo1 = 0x3094, 0x0000_72FF, 1;
    QspiIo2 = 0x3098, 0x0000_72FF, 1;
    QspiIo3 = 0x309C, 0x0000_72FF, 1;
    Dmic1Clk = 0x30A4, 0x0000_19FF, 2;
    Dmic1Dat = 0x30A8, 0x0000_19FF, 2;
    Dmic2Clk = 0x30AC, 0x0000_19FF, 2;
    Dmic2Dat = 0x30B0, 0x0000_19FF, 2;
    Dmic3Clk = 0x30B4, 0x0000_19FF, 2;
    Dmic3Dat = 0x30B8, 0x0000_19FF, 2;
    Gen1I2cScl = 0x30BC, 0x0000_1DFF, 1;
    Gen1I2cSda = 0x30C0, 0x0000_1DFF, 1;
    Gen2I2cScl = 0x30C4, 0x0000_1DFF, 1;
    Gen2I2cSda = 0x30C8, 0x0000_1DFF, 1;
    Gen3I2cScl = 0x30CC, 0x0000_1DFF, 1;
    Gen3I2cSda = 0x30D0, 0x0000_1DFF, 1;
    CamI2cScl = 0x30D4, 0x0000_1DFF, 2;
    CamI2cSda = 0x30D8, 0x0000_1DFF, 2;
    PwrI2cScl = 0x30DC, 0x0000_1DFF, 1;
    PwrI2cSda = 0x30E0, 0x0000_1DFF, 1;
    Uart1Tx = 0x30E4, 0x0000_19FF, 1;
    Uart1Rx = 0x30E8, 0x0000_19FF, 1;
    Uart1Rts = 0x30EC, 0x0000_19FF, 1;
    Uart1Cts = 0x30F0, 0x0000_19FF, 1;
    Uart2Tx = 0x30F4, 0x0000_19FF, 0;
    Uart2Rx = 0x30F8, 0x0000_19FF, 0;
    Uart2Rts = 0x30FC, 0x0000_19FF, 2;
    Uart2Cts = 0x3100, 0x0000_19FF, 2;
    Uart3Tx = 0x3104, 0x0000_19FF, 2;
    Uart3Rx = 0x3108, 0x0000_19FF, 2;
    Uart3Rts = 0x310C, 0x0000_19FF, 2;
    Uart3Cts = 0x3110, 0x0000_19FF, 2;
    Uart4Tx = 0x3114, 0x0000_19FF, 2;
    Uart4Rx = 0x3118, 0x0000_19FF, 2;
    Uart4Rts = 0x311C, 0x0000_19FF, 2;
    Uart4Cts = 0x3120, 0x0000_19FF, 2;
    Dap1Fs = 0x3124, 0x0000_72FF, 1;
    Dap1Din = 0x3128, 0x0000_72FF, 1;
    Dap1Dout = 0x312C, 0x0000_72FF, 1;
    Dap1Sclk = 0x3130, 0x0000_72FF, 1;
    Dap2Fs = 0x3134, 0x0000_72FF, 1;
    Dap2Din = 0x3138, 0x0000_72FF, 1;
    Dap2Dout = 0x313C, 0x0000_72FF, 1;
    Dap2Sclk = 0x3140, 0x0000_72FF, 1;
    Dap4Fs = 0x3144, 0x0000_72FF, 1;
    Dap4Din = 0x3148, 0x0000_72FF, 1;
    Dap4Dout = 0x314C, 0x0000_72FF, 1;
    Dap4Sclk = 0x3150, 0x0000_72FF, 1;
    Cam1Mclk = 0x3154, 0x0000_72FF, 1;
    Cam2Mclk = 0x3158, 0x0000_72FF, 1;
    JtagRtck = 0x315C, 0x0000_72FF, 1;
    Clk32kIn = 0x3160, 0x0000_118C, 255;
    Clk32kOut = 0x3164, 0x0000_72FF, 2;
    BattBcl = 0x3168, 0x0000_1DFF, 1;
    ClkReq = 0x316C, 0x0000_11CC, 255;
    CpuPwrReq = 0x3170, 0x0000_11CC, 255;
    PwrIntN = 0x3174, 0x0000_11CC, 255;
    Shutdown = 0x3178, 0x0000_11CC, 255;
    CorePwrReq = 0x317C, 0x0000_11CC, 255;
    AudMclk = 0x3180, 0x0000_19FF, 1;
    DvfsPwm = 0x3184, 0x0000_19FF, 0;
    DvfsClk = 0x3188, 0x0000_19FF, 0;
    GpioX1Aud = 0x318C, 0x0000_19FF, 0;
    GpioX3Aud = 0x3190, 0x0000_19FF, 0;
    GpioPcc7 = 0x3194, 0x0000_1DFF, 0;
    HdmiCec = 0x3198, 0x0000_1DFF, 1;
    HdmiIntDpHpd = 0x319C, 0x0000_1DFF, 1;
    SpdifOut = 0x31A0, 0x0000_19FF, 1;
    SpdifIn = 0x31A4, 0x0000_19FF, 1;
    UsbVbusEn0 = 0x31A8, 0x0000_1DFF, 1;
    UsbVbusEn1 = 0x31AC, 0x0000_1DFF, 1;
    DpHpd0 = 0x31B0, 0x0000_19FF, 1;
    WifiEn = 0x31B4, 0x0000_19FF, 0;
    WifiRst = 0x31B8, 0x0000_19FF, 0;
    WifiWakeAp = 0x31BC, 0x0000_19FF, 0;
    ApWakeBt = 0x31C0, 0x0000_19FF, 0;
    BtRst = 0x31C4, 0x0000_19FF, 0;
    BtWakeAp = 0x31C8, 0x0000_19FF, 0;
    ApWakeNfc = 0x31CC, 0x0000_19FF, 0;
    NfcEn = 0x31D0, 0x0000_19FF, 0;
    NfcInt = 0x31D4, 0x0000_19FF, 0;
    GpsEn = 0x31D8, 0x0000_19FF, 0;
    GpsRst = 0x31DC, 0x0000_19FF, 0;
    CamRst = 0x31E0, 0x0000_19FF, 1;
    CamAfEn = 0x31E4, 0x0000_19FF, 2;
    CamFlashEn = 0x31E8, 0x0000_19FF, 2;
    Cam1Pwdn = 0x31EC, 0x0000_19FF, 1;
    Cam2Pwdn = 0x31F0, 0x0000_19FF, 1;
    Cam1Strobe = 0x31F4, 0x0000_19FF, 1;
    LcdTe = 0x31F8, 0x0000_19FF, 1;
    LcdBlPwm = 0x31FC, 0x0000_19FF, 3;
    LcdBlEn = 0x3200, 0x0000_19FF, 0;
    LcdRst = 0x3204, 0x0000_19FF, 0;
    LcdGpio1 = 0x3208, 0x0000_19FF, 1;
    LcdGpio2 = 0x320C, 0x0000_19FF, 2;
    ApReady = 0x3210, 0x0000_19FF, 0;
    TouchRst = 0x3214, 0x0000_19FF, 0;
    TouchClk = 0x3218, 0x0000_19FF, 1;
    ModemWakeAp = 0x321C, 0x0000_19FF, 0;
    TouchInt = 0x3220, 0x0000_19FF, 0;
    MotionInt = 0x3224, 0x0000_19FF, 0;
    AlsProxInt = 0x3228, 0x0000_19FF, 0;
    TempAlert = 0x322C, 0x0000_19FF, 0;
    ButtonPowerOn = 0x3230, 0x0000_19FF, 0;
    ButtonVolUp = 0x3234, 0x0000_19FF, 0;
    ButtonVolDown = 0x3238, 0x0000_19FF, 0;
    ButtonSlideSw = 0x323C, 0x0000_19FF, 0;
    ButtonHome = 0x3240, 0x0000_19FF, 0;
    GpioPa6 = 0x3244, 0x0000_19FF, 1;
    GpioPe6 = 0x3248, 0x0000_19FF, 0;
    GpioPe7 = 0x324C, 0x0000_19FF, 0;
    GpioPh6 = 0x3250, 0x0000_19FF, 0;
    GpioPk0 = 0x3254, 0x0000_72FF, 2;
    GpioPk1 = 0x3258, 0x0000_72FF, 2;
    GpioPk2 = 0x325C, 0x0000_72FF, 2;
    GpioPk3 = 0x3260, 0x0000_72FF, 2;
    GpioPk4 = 0x3264, 0x0000_72FF, 1;
    GpioPk5 = 0x3268, 0x0000_72FF, 1;
    GpioPk6 = 0x326C, 0x0000_72FF, 1;
    GpioPk7 = 0x3270, 0x0000_72FF, 1;
    GpioPl0 = 0x3274, 0x0000_72FF, 0;
    GpioPl1 = 0x3278, 0x0000_72FF, 1;
    GpioPz0 = 0x327C, 0x0000_72FF, 1;
    GpioPz1 = 0x3280, 0x0000_72FF, 2;
    GpioPz2 = 0x3284, 0x0000_72FF, 2;
    GpioPz3 = 0x3288, 0x0000_72FF, 1;
    GpioPz4 = 0x328C, 0x0000_72FF, 1;
    GpioPz5 = 0x3290, 0x0000_72FF, 1;
    Sdmmc2Dat0 = 0x3294, 0x0001_F2FF, 2;
    Sdmmc2Dat1 = 0x3298, 0x0001_F2FF, 2;
    Sdmmc2Dat2 = 0x329C, 0x0001_F2FF, 2;
    Sdmmc2Dat3 = 0x32A0, 0x0001_F2FF, 2;
    Sdmmc2Dat4 = 0x32A4, 0x0001_F2FF, 2;
    Sdmmc2Dat5 = 0x32A8, 0x0001_F2FF, 2;
    Sdmmc2Dat6 = 0x32AC, 0x0001_F2FF, 2;
    Sdmmc2Dat7 = 0x32B0, 0x0001_F2FF, 2;
    Sdmmc2Clk = 0x32B4, 0x0001_F2FF, 2;
    Sdmmc2Clkb = 0x32B8, 0x0001_F2FF, 0;
    Sdmmc2Cmd = 0x32BC, 0x0001_F2FF, 2;
    Sdmmc2Dqs = 0x32C0, 0x0001_F2FF, 0;
    Sdmmc2Dqsb = 0x32C4, 0x0001_F2FF, 0;
}

drive_pads! {
    AlsProxInt = 0x8E4, 0x01F1_F000;
    ApReady = 0x8E8, 0x01F1_F000;
    ApWakeBt = 0x8EC, 0x01F1_F000;
    ApWakeNfc = 0x8F0, 0x01F1_F000;
    AudMclk = 0x8F4, 0x01F1_F000;
    BattBcl = 0x8F8, 0x01F1_F000;
    BtRst = 0x8FC, 0x01F1_F000;
    BtWakeAp = 0x900, 0x01F1_F000;
    ButtonHome = 0x904, 0x01F1_F000;
    ButtonPowerOn = 0x908, 0x01F1_F000;
    ButtonSlideSw = 0x90C, 0x01F1_F000;
    ButtonVolDown = 0x910, 0x01F1_F000;
    ButtonVolUp = 0x914, 0x01F1_F000;
    Cam1Mclk = 0x918, 0x01F1_F000;
    Cam1Pwdn = 0x91C, 0x01F1_F000;
    Cam1Strobe = 0x920, 0x01F1_F000;
    Cam2Mclk = 0x924, 0x01F1_F000;
    Cam2Pwdn = 0x928, 0x01F1_F000;
    CamAfEn = 0x92C, 0x01F1_F000;
    CamFlashEn = 0x930, 0x01F1_F000;
    CamI2cScl = 0x934, 0x01F1_F000;
    CamI2cSda = 0x938, 0x01F1_F000;
    CamRst = 0x93C, 0x01F1_F000;
    Clk32kIn = 0x940, 0x01F1_F000;
    Clk32kOut = 0x944, 0x01F1_F000;
    ClkReq = 0x948, 0x01F1_F000;
    CorePwrReq = 0x94C, 0x01F1_F000;
    CpuPwrReq = 0x950, 0x01F1_F000;
    Dap1Din = 0x954, 0xF000_0000;
    Dap1Dout = 0x958, 0xF000_0000;
    Dap1Fs = 0x95C, 0xF000_0000;
    Dap1Sclk = 0x960, 0xF000_0000;
    Dap2Din = 0x964, 0xF000_0000;
    Dap2Dout = 0x968, 0xF000_0000;
    Dap2Fs = 0x96C, 0xF000_0000;
    Dap2Sclk = 0x970, 0xF000_0000;
    Dap4Din = 0x974, 0x01F1_F000;
    Dap4Dout = 0x978, 0x01F1_F000;
    Dap4Fs = 0x97C, 0x01F1_F000;
    Dap4Sclk = 0x980, 0x01F1_F000;
    Dmic1Clk = 0x984, 0x01F1_F000;
    Dmic1Dat = 0x988, 0x01F1_F000;
    Dmic2Clk = 0x98C, 0x01F1_F000;
    Dmic2Dat = 0x990, 0x01F1_F000;
    Dmic3Clk = 0x994, 0x01F1_F000;
    Dmic3Dat = 0x998, 0x01F1_F000;
    DpHpd = 0x99C, 0x01F1_F000;
    DvfsClk = 0x9A0, 0x01F1_F000;
    DvfsPwm = 0x9A4, 0x01F1_F000;
    Gen1I2cScl = 0x9A8, 0x01F1_F000;
    Gen1I2cSda = 0x9AC, 0x01F1_F000;
    Gen2I2cScl = 0x9B0, 0x01F1_F000;
    Gen2I2cSda = 0x9B4, 0x01F1_F000;
    Gen3I2cScl = 0x9B8, 0x01F1_F000;
    Gen3I2cSda = 0x9BC, 0x01F1_F000;
    GpioPa6 = 0x9C0, 0x01F1_F000;
    GpioPcc7 = 0x9C4, 0x01F1_F000;
    GpioPe6 = 0x9C8, 0x01F1_F000;
    GpioPe7 = 0x9CC, 0x01F1_F000;
    GpioPh6 = 0x9D0, 0x01F1_F000;
    GpioPk0 = 0x9D4, 0xF000_0000;
    GpioPk1 = 0x9D8, 0xF000_0000;
    GpioPk2 = 0x9DC, 0xF000_0000;
    GpioPk3 = 0x9E0, 0xF000_0000;
    GpioPk4 = 0x9E4, 0xF000_0000;
    GpioPk5 = 0x9E8, 0xF000_0000;
    GpioPk6 = 0x9EC, 0xF000_0000;
    GpioPk7 = 0x9F0, 0xF000_0000;
    GpioPl0 = 0x9F4, 0xF000_0000;
    GpioPl1 = 0x9F8, 0xF000_0000;
    GpioPz0 = 0x9FC, 0x07F7_F000;
    GpioPz1 = 0xA00, 0x07F7_F000;
    GpioPz2 = 0xA04, 0x07F7_F000;
    GpioPz3 = 0xA08, 0x07F7_F000;
    GpioPz4 = 0xA0C, 0x07F7_F000;
    GpioPz5 = 0xA10, 0x07F7_F000;
    GpioX1Aud = 0xA14, 0x01F1_F000;
    GpioX3Aud = 0xA18, 0x01F1_F000;
    GpsEn = 0xA1C, 0x01F1_F000;
    GpsRst = 0xA20, 0x01F1_F000;
    HdmiCec = 0xA24, 0x01F1_F000;
    HdmiIntDpHpd = 0xA28, 0x01F1_F000;
    JtagRtck = 0xA2C, 0x01F1_F000;
    LcdBlEn = 0xA30, 0x01F1_F000;
    LcdBlPwm = 0xA34, 0x01F1_F000;
    LcdGpio1 = 0xA38, 0x01F1_F000;
    LcdGpio2 = 0xA3C, 0x01F1_F000;
    LcdRst = 0xA40, 0x01F1_F000;
    LcdTe = 0xA44, 0x01F1_F000;
    ModemWakeAp = 0xA48, 0x01F1_F000;
    MotionInt = 0xA4C, 0x01F1_F000;
    NfcEn = 0xA50, 0x01F1_F000;
    NfcInt = 0xA54, 0x01F1_F000;
    PexL0ClkReqN = 0xA58, 0x01F1_F000;
    PexL0RstN = 0xA5C, 0x01F1_F000;
    PexL1ClkreqN = 0xA60, 0x01F1_F000;
    PexL1RstN = 0xA64, 0x01F1_F000;
    PexWakeN = 0xA68, 0x01F1_F000;
    PwrI2cScl = 0xA6C, 0x01F1_F000;
    PwrI2cSda = 0xA70, 0x01F1_F000;
    PwrIntN = 0xA74, 0x01F1_F000;
    QspiComp = 0xA78, 0x07F7_F000;
    QspiSck = 0xA90, 0xF000_0000;
    SataLedActive = 0xA94, 0x01F1_F000;
    Sdmmc1Pad = 0xA98, 0xF7F7_F000;
    Sdmmc3Pad = 0xAB0, 0xF7F7_F000;
    Shutdown = 0xAC8, 0x01F1_F000;
    SpdifIn = 0xACC, 0x01F1_F000;
    SpdifOut = 0xAD0, 0x01F1_F000;
    Spi1Cs0 = 0xAD4, 0xF000_0000;
    Spi1Cs1 = 0xAD8, 0xF000_0000;
    Spi1Miso = 0xADC, 0xF000_0000;
    Spi1Mosi = 0xAE0, 0xF000_0000;
    Spi1Sck = 0xAE4, 0xF000_0000;
    Spi2Cs0 = 0xAE8, 0xF000_0000;
    Spi2Cs1 = 0xAEC, 0xF000_0000;
    Spi2Miso = 0xAF0, 0xF000_0000;
    Spi2Mosi = 0xAF4, 0xF000_0000;
    Spi2Sck = 0xAF8, 0xF000_0000;
    Spi4Cs0 = 0xAFC, 0xF000_0000;
    Spi4Miso = 0xB00, 0xF000_0000;
    Spi4Mosi = 0xB04, 0xF000_0000;
    Spi4Sck = 0xB08, 0xF000_0000;
    TempAlert = 0xB0C, 0x01F1_F000;
    TouchClk = 0xB10, 0x01F1_F000;
    TouchInt = 0xB14, 0x01F1_F000;
    TouchRst = 0xB18, 0x01F1_F000;
    Uart1Cts = 0xB1C, 0x01F1_F000;
    Uart1Rts = 0xB20, 0x01F1_F000;
    Uart1Rx = 0xB24, 0x01F1_F000;
    Uart1Tx = 0xB28, 0x01F1_F000;
    Uart2Cts = 0xB2C, 0x01F1_F000;
    Uart2Rts = 0xB30, 0x01F1_F000;
    Uart2Rx = 0xB34, 0x01F1_F000;
    Uart2Tx = 0xB38, 0x01F1_F000;
    Uart3Cts = 0xB3C, 0x01F1_F000;
    Uart3Rts = 0xB40, 0x01F1_F000;
    Uart3Rx = 0xB44, 0x01F1_F000;
    Uart3Tx = 0xB48, 0x01F1_F000;
    Uart4Cts = 0xB4C, 0x01F1_F000;
    Uart4Rts = 0xB50, 0x01F1_F000;
    Uart4Rx = 0xB54, 0x01F1_F000;
    Uart4Tx = 0xB58, 0x01F1_F000;
    UsbVbusEn0 = 0xB5C, 0x01F1_F000;
    UsbVbusEn1 = 0xB60, 0x01F1_F000;
    WifiEn = 0xB64, 0x01F1_F000;
    WifiRst = 0xB68, 0x01F1_F000;
    WifiWakeAp = 0xB6C, 0x01F1_F000;
}
