// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// Something that can wake the console.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum WakeEvent {
    PexWakeN = 0x00,
    GpioPortA6 = 0x01,
    QspiCsN = 0x02,
    Spi2Mosi = 0x03,
    ExtconDetS = 0x04,
    McuIrq = 0x05,
    Uart2Cts = 0x06,
    Uart3Cts = 0x07,
    WifiWakeAp = 0x08,
    AoTag2Pmc = 0x09,
    ExtconDetU = 0x0A,
    NfcInt = 0x0B,
    Gen1I2cSda = 0x0C,
    Gen2I2cSda = 0x0D,
    CradleIrq = 0x0E,
    GpioPortK6 = 0x0F,
    RtcIrq = 0x10,
    Sdmmc1Dat1 = 0x11,
    Sdmmc2Dat1 = 0x12,
    HdmiCec = 0x13,
    Gen3I2cSda = 0x14,
    GpioPortL1 = 0x15,
    #[doc(alias = "WakeEvent_Clk_32kOut")]
    Clk32kOut = 0x16,
    PwrI2cSda = 0x17,
    ButtonPowerOn = 0x18,
    ButtonVolUp = 0x19,
    ButtonVolDown = 0x1A,
    ButtonSlideSw = 0x1B,
    ButtonHome = 0x1C,
    AlsProxInt = 0x20,
    TempAlert = 0x21,
    Bq24190Irq = 0x22,
    SdCd = 0x23,
    GpioPortZ2 = 0x24,
    Utmip0 = 0x27,
    Utmip1 = 0x28,
    Utmip2 = 0x29,
    Utmip3 = 0x2A,
    Uhsic = 0x2B,
    Wake2PmcXusbSystem = 0x2C,
    Sdmmc3Dat1 = 0x2D,
    Sdmmc4Dat1 = 0x2E,
    CamI2cScl = 0x2F,
    CamI2cSda = 0x30,
    GpioPortZ5 = 0x31,
    DpHpd0 = 0x32,
    PwrIntN = 0x33,
    BtWakeAp = 0x34,
    HdmiIntDpHpd = 0x35,
    UsbVbusEn0 = 0x36,
    UsbVbusEn1 = 0x37,
    LcdRst = 0x38,
    LcdGpio1 = 0x39,
    LcdGpio2 = 0x3A,
    Uart4Cts = 0x3B,
    ModemWakeAp = 0x3D,
    TouchInt = 0x3E,
    MotionInt = 0x3F,
}

/// The level of a pin that wakes the console.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum WakeEventLevel {
    Low = 0,
    High = 1,
    /// The opposite of the level when the console goes to sleep.
    Auto = 2,
}
