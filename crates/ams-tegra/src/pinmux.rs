// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The pin multiplexer. It shares its mapping with [`apb_misc`](crate::apb_misc).
//!
//! Upstream's names have a `PINMUX_` prefix.

use ams_reg::{fields, registers, values};

use crate::Switch;

registers! {
    /// The pin multiplexer. It shares its mapping with [`apb_misc`](crate::apb_misc).
    pub block Pinmux: 0x4000;

    AUX_SDMMC1_CLK = 0x3000;
    AUX_SDMMC1_CMD = 0x3004;
    AUX_SDMMC1_DAT3 = 0x3008;
    AUX_SDMMC1_DAT2 = 0x300C;
    AUX_SDMMC1_DAT1 = 0x3010;
    AUX_SDMMC1_DAT0 = 0x3014;

    AUX_DMIC3_CLK = 0x30B4;

    AUX_GEN1_I2C_SCL = 0x30BC;
    AUX_GEN1_I2C_SDA = 0x30C0;
    AUX_PWR_I2C_SCL = 0x30DC;
    AUX_PWR_I2C_SDA = 0x30E0;

    AUX_UART1_TX = 0x30E4;
    AUX_UART1_RX = 0x30E8;
    AUX_UART1_RTS = 0x30EC;
    AUX_UART1_CTS = 0x30F0;
    AUX_UART2_TX = 0x30F4;
    AUX_UART2_RX = 0x30F8;
    AUX_UART2_RTS = 0x30FC;
    AUX_UART2_CTS = 0x3100;
    AUX_UART3_TX = 0x3104;
    AUX_UART3_RX = 0x3108;
    AUX_UART3_RTS = 0x310C;
    AUX_UART3_CTS = 0x3110;
    AUX_DVFS_PWM = 0x3184;
    AUX_NFC_EN = 0x31D0;
    AUX_NFC_INT = 0x31D4;
    AUX_CAM_FLASH_EN = 0x31E8;
    AUX_LCD_BL_PWM = 0x31FC;
    AUX_LCD_BL_EN = 0x3200;
    AUX_LCD_RST = 0x3204;
    AUX_GPIO_PA6 = 0x3244;
    AUX_GPIO_PE6 = 0x3248;
    AUX_GPIO_PH6 = 0x3250;
}

fields! {
    Pinmux:

    /// The function of a pad, as a number.
    AUX_PM = 0, 2;
    AUX_PUPD: AuxPupd = 2;
    AUX_TRISTATE: AuxTristate = 4;
    AUX_PARK: AuxPark = 5;
    AUX_E_INPUT: Switch = 6;
    AUX_LOCK: Switch = 7;
    AUX_E_LPDR: Switch = 8;
    AUX_E_HSM: Switch = 9;
    AUX_E_IO_HV: Switch = 10;
    AUX_E_OD: Switch = 11;
    AUX_E_SCHMT: Switch = 12;
    AUX_DRV_TYPE = 13, 2;
    AUX_PREEMP: Switch = 15;
    AUX_IO_RESET: Switch = 16;

    AUX_SDMMC1_CLK_PM: Sdmmc1Function = 0;
    AUX_SDMMC1_CMD_PM: Sdmmc1Function = 0;
    AUX_SDMMC1_DAT3_PM: Sdmmc1Function = 0;
    AUX_SDMMC1_DAT2_PM: Sdmmc1Function = 0;
    AUX_SDMMC1_DAT1_PM: Sdmmc1Function = 0;
    AUX_SDMMC1_DAT0_PM: Sdmmc1Function = 0;

    AUX_DMIC3_CLK_PM: AuxDmic3ClkPm = 0;

    AUX_GEN1_I2C_PM: AuxGen1I2cPm = 0;
    AUX_PWR_I2C_PM: AuxPwrI2cPm = 0;

    AUX_UART1_PM: AuxUart1Pm = 0;
    AUX_UART2_PM: AuxUart2Pm = 0;
    AUX_UART3_PM: AuxUart3Pm = 0;

    AUX_DVFS_PWM_PM: AuxDvfsPwmPm = 0;

    AUX_LCD_BL_PWM_PM: AuxLcdBlPwmPm = 0;

    AUX_GPIO_PA6_PM: AuxGpioPa6Pm = 0;
    AUX_GPIO_PE6_PM: AuxGpioPe6Pm = 0;
    AUX_GPIO_PH6_PM: AuxGpioPh6Pm = 0;

    DRIVE_DRVDN = 12, 5;
    DRIVE_DRVUP = 20, 5;
    /// Some pads have wider fields for their strength.
    DRIVE_CZ_DRVDN = 12, 7;
    DRIVE_CZ_DRVUP = 20, 7;
    DRIVE_SLWR = 28, 2;
    DRIVE_SLWF = 30, 2;
}

values! {
    pub enum AuxPupd { None, PullDown, PullUp, Rsvd }

    pub enum AuxTristate { Passthrough, Tristate }

    pub enum AuxPark { Normal, Parked }

    pub enum Sdmmc1Function { Sdmmc1, Rsvd1, Rsvd2, Rsvd3 }

    pub enum AuxDmic3ClkPm { Dmic3, I2s5a, Rsvd2, Rsvd3 }

    pub enum AuxGen1I2cPm { I2c1, Rsvd1, Rsvd2, Rsvd3 }

    pub enum AuxPwrI2cPm { I2cpmu, Rsvd1, Rsvd2, Rsvd3 }

    pub enum AuxUart1Pm { Uarta, Rsvd1, Rsvd2, Rsvd3 }

    pub enum AuxUart2Pm { Uartb, I2s4a, Rsvd2, Uart }

    pub enum AuxUart3Pm { Uartc, Spi4, Rsvd2, Rsvd3 }

    pub enum AuxDvfsPwmPm { Rsvd0, Cldvfs, Spi3, Rsvd3 }

    pub enum AuxLcdBlPwmPm { Displaya, Pwm0, Sor0, Rsvd3 }

    pub enum AuxGpioPa6Pm { Sata, Rsvd1, Rsvd2, Rsvd3 }

    pub enum AuxGpioPe6Pm { Rsvd0, I2s5a, Pwm2, Rsvd3 }

    pub enum AuxGpioPh6Pm { Rsvd0, Rsvd1, Rsvd2, Rsvd3 }
}
