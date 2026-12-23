// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

crate::open_enum! {
    /// A value that the secure monitor knows about the console or about itself.
    pub struct ConfigItem(u32) {
        DISABLE_PROGRAM_VERIFICATION = 1,
        DRAM_ID = 2,
        /// The interrupt that tells the end of an operation of the security engine.
        SECURITY_ENGINE_INTERRUPT_NUMBER = 3,
        FUSE_VERSION = 4,
        HARDWARE_TYPE = 5,
        HARDWARE_STATE = 6,
        IS_RECOVERY_BOOT = 7,
        DEVICE_ID = 8,
        /// \[1.0.0-3.0.2\]
        BOOT_REASON = 9,
        MEMORY_MODE = 10,
        IS_DEVELOPMENT_FUNCTION_ENABLED = 11,
        KERNEL_CONFIGURATION = 12,
        IS_CHARGER_HIZ_MODE_ENABLED = 13,
        RETAIL_INTERACTIVE_DISPLAY_STATE = 14,
        REGULATOR_TYPE = 15,
        DEVICE_UNIQUE_KEY_GENERATION = 16,
        /// This one fills four registers.
        PACKAGE2_HASH = 17,
        UNKNOWN_18 = 18,

        // Only the secure monitor of Atmosphère has the rest.
        EXOSPHERE_API_VERSION = 65000,
        EXOSPHERE_NEEDS_REBOOT = 65001,
        EXOSPHERE_NEEDS_SHUTDOWN = 65002,
        EXOSPHERE_GIT_COMMIT_HASH = 65003,
        EXOSPHERE_HAS_RCM_BUG_PATCH = 65004,
        EXOSPHERE_BLANK_PROD_INFO = 65005,
        EXOSPHERE_ALLOW_CAL_WRITES = 65006,
        EXOSPHERE_EMUMMC_TYPE = 65007,
        EXOSPHERE_PAYLOAD_ADDRESS = 65008,
        EXOSPHERE_LOG_CONFIGURATION = 65009,
        EXOSPHERE_FORCE_ENABLE_USB30 = 65010,
        EXOSPHERE_SUPPORTED_HOS_VERSION = 65011,
        /// The version before the exact one is known. Only the startup code asks for it.
        EXOSPHERE_APPROXIMATE_API_VERSION = 65012,
    }
}

crate::open_enum! {
    /// The model of the console, as [`ConfigItem::HARDWARE_TYPE`] tells it.
    pub struct HardwareType(u32) {
        ICOSA = 0,
        COPPER = 1,
        HOAG = 2,
        IOWA = 3,
        CALCIO = 4,
        AULA = 5,
    }
}

crate::open_enum! {
    /// Who the console was made for, as [`ConfigItem::HARDWARE_STATE`] tells it.
    pub struct HardwareState(u32) {
        DEVELOPMENT = 0,
        PRODUCTION = 1,
    }
}

crate::open_enum! {
    /// Whether the console is for a shop, as [`ConfigItem::RETAIL_INTERACTIVE_DISPLAY_STATE`] tells
    /// it.
    pub struct RetailInteractiveDisplayState(u32) {
        DISABLED = 0,
        ENABLED = 1,
    }
}
