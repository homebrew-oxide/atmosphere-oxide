// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_exo_se::{AesBlock, RSA_SIZE};
use bytemuck::{Pod, Zeroable};

use crate::key_generation::{MAX, OLD_DEVICE_MASTER_KEY_COUNT, OLD_MASTER_KEY_COUNT};
use crate::layout::{MemoryRegion, VIRTUAL_TZRAM_VOLATILE_DATA, VIRTUAL_TZRAM_VOLATILE_STACK};
use crate::{BootConfig, EmummcConfiguration, SecureMonitorConfiguration};

/// What the secure monitor keeps while the console sleeps.
///
/// The keys in it are encrypted with a random key from the security engine.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct ConfigurationContext {
    pub secmon: SecureMonitorConfiguration,
    pub emummc: EmummcConfiguration,
    reserved_emummc: [u8; 0x10],
    pub sealed_device_keys: [AesBlock; MAX],
    pub sealed_master_keys: [AesBlock; MAX],
    pub boot_config: BootConfig,
    pub rsa_private_exponents: [[u8; RSA_SIZE]; 4],
    /// Free for variables of the monitor.
    pub misc_data: [u8; 0x220],
}

const _: () = {
    assert!(size_of::<ConfigurationContext>() == 0xFC0);
    assert!(core::mem::offset_of!(ConfigurationContext, sealed_device_keys) == 0x1A0);
};

impl fmt::Debug for ConfigurationContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigurationContext")
            .field("secmon", &self.secmon)
            .finish_non_exhaustive()
    }
}

/// Keys and key sources that the monitor uses only while it boots.
///
/// They belong to Nintendo, so they are an input of the build. The layout is
/// the one of `secmon_boot_key_data.s` in upstream.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct VolatileKeys {
    pub boot_config_rsa_modulus: [u8; RSA_SIZE],
    pub package2_dev_rsa_modulus: [u8; RSA_SIZE],
    pub package2_prod_rsa_modulus: [u8; RSA_SIZE],
    pub package2_aes_key: AesBlock,
    pub master_key_source: AesBlock,
    pub device_master_key_source_kek_source: AesBlock,
    pub mariko_dev_master_kek_source: AesBlock,
    pub mariko_prod_master_kek_source: AesBlock,
    /// The first one decrypts to zeros with the newest key. Each of the others
    /// decrypts to the key before.
    pub dev_master_key_vectors: [AesBlock; OLD_MASTER_KEY_COUNT + 1],
    pub prod_master_key_vectors: [AesBlock; OLD_MASTER_KEY_COUNT + 1],
    pub device_master_key_source_sources: [AesBlock; OLD_DEVICE_MASTER_KEY_COUNT],
    pub dev_device_master_kek_sources: [AesBlock; OLD_DEVICE_MASTER_KEY_COUNT],
    pub prod_device_master_kek_sources: [AesBlock; OLD_DEVICE_MASTER_KEY_COUNT],
}

const _: () = assert!(size_of::<VolatileKeys>() <= 0x1000);

impl fmt::Debug for VolatileKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VolatileKeys").finish_non_exhaustive()
    }
}

impl VolatileKeys {
    #[doc(alias = "GetPackage2RsaModulus")]
    pub const fn package2_rsa_modulus(&self, is_production: bool) -> &[u8; RSA_SIZE] {
        if is_production {
            &self.package2_prod_rsa_modulus
        } else {
            &self.package2_dev_rsa_modulus
        }
    }

    #[doc(alias = "GetMarikoMasterKekSource")]
    pub const fn mariko_master_kek_source(&self, is_production: bool) -> &AesBlock {
        if is_production {
            &self.mariko_prod_master_kek_source
        } else {
            &self.mariko_dev_master_kek_source
        }
    }

    #[doc(alias = "GetMasterKeyVector")]
    pub const fn master_key_vectors(
        &self,
        is_production: bool,
    ) -> &[AesBlock; OLD_MASTER_KEY_COUNT + 1] {
        if is_production {
            &self.prod_master_key_vectors
        } else {
            &self.dev_master_key_vectors
        }
    }

    #[doc(alias = "GetDeviceMasterKekSource")]
    pub const fn device_master_kek_sources(
        &self,
        is_production: bool,
    ) -> &[AesBlock; OLD_DEVICE_MASTER_KEY_COUNT] {
        if is_production {
            &self.prod_device_master_kek_sources
        } else {
            &self.dev_device_master_kek_sources
        }
    }
}

/// Memory of the monitor that is lost while the console sleeps.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct VolatileData {
    #[doc(alias = "GetSecurityEngineEphemeralWorkBlock")]
    pub se_work_block: AesBlock,
    /// Random bytes for later. During the boot, it has the package 2 header.
    #[doc(alias = "GetRandomBytesCache")]
    pub random_cache: [u8; 0x400],
    reserved: [u8; 0x30],
    warmboot_stack: [u8; 0x380],
    core012_smc_stack: [u8; 0x6C0],
    core_exception_stacks: [[u8; 0x80]; 3],
}

const _: () = assert!(size_of::<VolatileData>() == 0x1000);

impl fmt::Debug for VolatileData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VolatileData").finish_non_exhaustive()
    }
}

/// Where the stacks of the monitor end, which is where they start to grow.
pub mod stack {
    use core::mem::offset_of;

    use super::*;

    const fn end(offset: usize, size: usize) -> u64 {
        let region: MemoryRegion = VIRTUAL_TZRAM_VOLATILE_DATA;
        region.start() + (offset + size) as u64
    }

    #[doc(alias = "WarmbootStackAddress")]
    pub const WARMBOOT: u64 = end(offset_of!(VolatileData, warmboot_stack), 0x380);
    /// For the cores 0 to 2, which share a stack for secure monitor calls.
    #[doc(alias = "Core012SmcStackAddress")]
    pub const CORE012_SMC: u64 = end(offset_of!(VolatileData, core012_smc_stack), 0x6C0);
    #[doc(alias = "Core3SmcStackAddress")]
    pub const CORE3_SMC: u64 = VIRTUAL_TZRAM_VOLATILE_STACK.end();
    /// For the cores 0 to 2. Core 3 has room below its other stack.
    #[doc(alias = "Core0ExceptionStackAddress")]
    #[doc(alias = "Core1ExceptionStackAddress")]
    #[doc(alias = "Core2ExceptionStackAddress")]
    pub const CORE_EXCEPTION: [u64; 3] = [
        end(offset_of!(VolatileData, core_exception_stacks), 0x80),
        end(offset_of!(VolatileData, core_exception_stacks), 0x100),
        end(offset_of!(VolatileData, core_exception_stacks), 0x180),
    ];
}
