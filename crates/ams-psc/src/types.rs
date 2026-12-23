// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::open_enums;

open_enums! {
    /// A part of the system that prepares for sleep.
    pub struct PmModuleId(u32) {
        RESERVED0 = 0,
        USB = 4,
        ETHERNET = 5,
        FGM = 6,
        PCV_CLOCK = 7,
        PCV_VOLTAGE = 8,
        GPIO = 9,
        PINMUX = 10,
        UART = 11,
        I2C = 12,
        I2C_PCV = 13,
        SPI = 14,
        PWM = 15,
        PSM = 16,
        TC = 17,
        OMM = 18,
        PCIE = 19,
        LBL = 20,
        DISPLAY = 21,
        HID = 24,
        WLAN_SOCKETS = 25,
        FS = 27,
        AUDIO = 28,
        TMA_HOST_IO = 30,
        BLUETOOTH = 31,
        BPC = 32,
        FAN = 33,
        PCM = 34,
        NFC = 35,
        APM = 36,
        BTM = 37,
        NIFM = 38,
        GPIO_LOW = 39,
        NPNS = 40,
        LM = 41,
        BCAT = 42,
        TIME = 43,
        PCTL = 44,
        ERPT = 45,
        EUPLD = 46,
        FRIENDS = 47,
        BGTC = 48,
        ACCOUNT = 49,
        SASBUS = 50,
        NTC = 51,
        IDLE = 52,
        TCAP = 53,
        PSM_LOW = 54,
        NDD = 55,
        OLSC = 56,
        NS = 61,
        NVSERVICES = 101,
        SPSM = 127,
    }

    /// What the console is about to do.
    pub struct PmState(u32) {
        FULL_AWAKE = 0,
        MINIMUM_AWAKE = 1,
        SLEEP_READY = 2,
        ESSENTIAL_SERVICES_SLEEP_READY = 3,
        ESSENTIAL_SERVICES_AWAKE = 4,
        SHUTDOWN_READY = 5,
        UNKNOWN = 6,
    }
}

/// How long a chain of modules that depend on each other can be.
#[doc(alias = "MaximumDependencyLevels")]
pub const MAX_DEPENDENCY_LEVELS: u32 = 20;
