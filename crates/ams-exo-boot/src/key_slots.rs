// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the key slots of the security engine are for.
//!
//! Some slots have a different use during the boot.

use ams_exo_se::{AesKeySlot, RsaKeySlot};

macro_rules! slots {
    ($($(#[$attribute:meta])* $name:ident: $type:ident = $index:literal;)*) => {
        $($(#[$attribute])* pub const $name: $type = $type::new($index);)*
    };
}

slots! {
    /// The first of the slots for the normal world.
    #[doc(alias = "AesKeySlot_UserStart")]
    USER_START: AesKeySlot = 0;
    #[doc(alias = "AesKeySlot_TzramSaveKek")]
    TZRAM_SAVE_KEK: AesKeySlot = 2;
    #[doc(alias = "AesKeySlot_TzramSaveKey")]
    TZRAM_SAVE_KEY: AesKeySlot = 3;
    #[doc(alias = "AesKeySlot_UserLast")]
    USER_LAST: AesKeySlot = 5;
    /// The first of the slots for the secure monitor.
    #[doc(alias = "AesKeySlot_SecmonStart")]
    SECMON_START: AesKeySlot = 8;
    #[doc(alias = "AesKeySlot_Temporary")]
    TEMPORARY: AesKeySlot = 8;
    #[doc(alias = "AesKeySlot_Smc")]
    SMC: AesKeySlot = 9;
    #[doc(alias = "AesKeySlot_RandomForUserWrap")]
    RANDOM_FOR_USER_WRAP: AesKeySlot = 10;
    #[doc(alias = "AesKeySlot_RandomForKeyStorageWrap")]
    RANDOM_FOR_KEY_STORAGE_WRAP: AesKeySlot = 11;
    #[doc(alias = "AesKeySlot_DeviceMaster")]
    DEVICE_MASTER: AesKeySlot = 12;
    #[doc(alias = "AesKeySlot_Master")]
    MASTER: AesKeySlot = 13;
    #[doc(alias = "AesKeySlot_Device")]
    DEVICE: AesKeySlot = 15;

    /// Only during the boot.
    #[doc(alias = "AesKeySlot_TsecRootDev")]
    TSEC_ROOT_DEV: AesKeySlot = 11;
    /// Only during the boot.
    #[doc(alias = "AesKeySlot_Tsec")]
    TSEC: AesKeySlot = 12;
    /// Only during the boot.
    #[doc(alias = "AesKeySlot_TsecRoot")]
    TSEC_ROOT: AesKeySlot = 13;
    /// Only during the boot.
    #[doc(alias = "AesKeySlot_SecureBoot")]
    SECURE_BOOT: AesKeySlot = 14;
    /// Only during the boot.
    #[doc(alias = "AesKeySlot_SecureStorage")]
    SECURE_STORAGE: AesKeySlot = 15;
    /// Only during the boot.
    #[doc(alias = "AesKeySlot_DeviceMasterKeySourceKekErista")]
    DEVICE_MASTER_KEY_SOURCE_KEK_ERISTA: AesKeySlot = 10;
    /// Only during the boot.
    #[doc(alias = "AesKeySlot_MasterKek")]
    MASTER_KEK: AesKeySlot = 13;
    /// Only during the boot.
    #[doc(alias = "AesKeySlot_DeviceMasterKeySourceKekMariko")]
    DEVICE_MASTER_KEY_SOURCE_KEK_MARIKO: AesKeySlot = 14;
    /// Only during the boot, and only on Mariko.
    #[doc(alias = "AesKeySlot_MarikoKek")]
    MARIKO_KEK: AesKeySlot = 12;
    /// Only during the boot, and only on Mariko.
    #[doc(alias = "AesKeySlot_MarikoBek")]
    MARIKO_BEK: AesKeySlot = 13;

    /// Only in the boot loader.
    #[doc(alias = "AesKeySlot_BootloaderSystem0")]
    BOOTLOADER_SYSTEM0: AesKeySlot = 2;
    /// Only in the boot loader.
    #[doc(alias = "AesKeySlot_BootloaderSystem1")]
    BOOTLOADER_SYSTEM1: AesKeySlot = 3;
    /// Only in the boot loader.
    #[doc(alias = "AesKeySlot_BootloaderDeviceMaster")]
    BOOTLOADER_DEVICE_MASTER: AesKeySlot = 6;
    /// Only in the boot loader.
    #[doc(alias = "AesKeySlot_BootloaderMaster")]
    BOOTLOADER_MASTER: AesKeySlot = 7;
    /// Only in the boot loader.
    #[doc(alias = "AesKeySlot_BootloaderTemporary")]
    BOOTLOADER_TEMPORARY: AesKeySlot = 8;

    #[doc(alias = "RsaKeySlot_Temporary")]
    RSA_TEMPORARY: RsaKeySlot = 0;
    #[doc(alias = "RsaKeySlot_PrivateKey")]
    RSA_PRIVATE_KEY: RsaKeySlot = 1;
}

/// Returns the slot if it is one of those for the normal world.
#[doc(alias = "IsUserAesKeySlot")]
pub fn user_slot(index: u64) -> Option<AesKeySlot> {
    (index <= USER_LAST.index() as u64).then(|| AesKeySlot::new(index as u32))
}
