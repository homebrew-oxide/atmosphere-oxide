// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::ops::Range;

use ams_fs::{Storage, check_offset_and_size};
use ams_os::Mutex;
use ams_results::Result;

use super::forward_storage_methods;
use super::sectored::SectoredStorage;

/// The boot configurations for the boot ROM are in front of this offset, one after the other.
const BCT_END: i64 = 0xF_C000;
#[doc(alias = "BctSize")]
const BCT_SIZE: i64 = 0x4000;
/// Where the public key is in a boot configuration. A wrong key makes the boot ROM of a console with
/// the RCM bug stop in recovery mode, which is how AutoRCM works.
#[doc(alias("BctPubkStart", "BctPubkEnd"))]
const BCT_PUBLIC_KEY: Range<i64> = 0x210..0x310;

/// The encrypted key blobs of the first hardware revision. Nothing can restore them.
#[doc(alias("EksStart", "EksEnd"))]
const EKS: Range<i64> = 0x18_0000..0x18_4000;

/// The first two boot configurations, which start another boot loader if it has its own key.
const MAIN_BCTS: Range<i64> = 0..2 * BCT_SIZE;
/// The other boot loader is from here on.
const CUSTOM_BOOT_LOADER: i64 = 0x38_0000;

/// Several clients can have the partition open. Writes to parts of a sector read it first.
static ACCESS: Mutex<()> = Mutex::new(());

pub const PUBLIC_KEY_SIZE: usize = 0x100;

/// Returns the parts of a write that are before and after a region.
fn outside(region: Range<i64>, offset: i64, buffer: &[u8]) -> [(i64, &[u8]); 2] {
    let index = |position: i64| (position - offset).clamp(0, buffer.len() as i64) as usize;
    let end = index(region.end);
    [
        (offset, &buffer[..index(region.start)]),
        (offset + end as i64, &buffer[end..]),
    ]
}

/// The partition with the first boot loader. It protects what the console needs to start.
///
/// Writes to protected areas succeed and do nothing.
#[derive(Debug)]
pub struct Boot0Storage<S> {
    base: SectoredStorage<S>,
    can_change_public_keys: bool,
}

impl<S: Storage> Boot0Storage<S> {
    /// On consoles with the RCM bug, `ns` must not remove AutoRCM, but homebrew can change it. On
    /// others, AutoRCM would make the console useless, so only `ns` can change the keys.
    #[doc(alias = "CanModifyBctPublicKey")]
    pub fn new(storage: S, is_rcm_bug_patched: bool, is_ns: bool, is_hbl: bool) -> Self {
        Self {
            base: SectoredStorage(storage),
            can_change_public_keys: if is_rcm_bug_patched { is_ns } else { is_hbl },
        }
    }

    fn write_part(&self, offset: i64, buffer: &[u8]) -> Result {
        if self.can_change_public_keys {
            return self.base.write(offset, buffer);
        }
        let (mut offset, mut buffer) = (offset, buffer);
        while !buffer.is_empty() && offset < BCT_END {
            let start = offset - offset % BCT_SIZE;
            let size = buffer.len().min((start + BCT_SIZE - offset) as usize);
            let (part, rest) = buffer.split_at(size);
            let key = start + BCT_PUBLIC_KEY.start..start + BCT_PUBLIC_KEY.end;
            for (offset, part) in outside(key, offset, part) {
                self.base.write(offset, part)?;
            }
            offset += size as i64;
            buffer = rest;
        }
        self.base.write(offset, buffer)
    }
}

impl<S: Storage> Storage for Boot0Storage<S> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        let _access = ACCESS.lock();
        self.base.read(offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let _access = ACCESS.lock();
        check_offset_and_size(offset, buffer.len() as i64)?;
        for (offset, part) in outside(EKS, offset, buffer) {
            self.write_part(offset, part)?;
        }
        Ok(())
    }

    forward_storage_methods!();
}

/// The partition with the first boot loader when another boot loader with its own key is there.
///
/// It keeps that boot loader, and `ns` does not see it.
#[derive(Debug)]
pub struct CustomPublicKeyBoot0Storage<S> {
    base: SectoredStorage<S>,
    is_mariko: bool,
    is_ns: bool,
}

impl<S: Storage> CustomPublicKeyBoot0Storage<S> {
    pub fn new(storage: S, is_mariko: bool, is_ns: bool) -> Self {
        Self {
            base: SectoredStorage(storage),
            is_mariko,
            is_ns,
        }
    }
}

impl<S: Storage> Storage for CustomPublicKeyBoot0Storage<S> {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let _access = ACCESS.lock();
        check_offset_and_size(offset, buffer.len() as i64)?;
        let main_size = match self.is_ns {
            true => (MAIN_BCTS.end - offset).clamp(0, buffer.len() as i64) as usize,
            false => 0,
        };
        // The safe mode has valid ones, which are the same otherwise.
        let (main, rest) = buffer.split_at_mut(main_size);
        self.base.read(offset + MAIN_BCTS.end, main)?;
        self.base.read(offset + main_size as i64, rest)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let _access = ACCESS.lock();
        check_offset_and_size(offset, buffer.len() as i64)?;
        let [_, (offset, buffer)] = outside(MAIN_BCTS, offset, buffer);
        let [(offset, buffer), _] = outside(CUSTOM_BOOT_LOADER..i64::MAX, offset, buffer);
        if self.is_mariko {
            return self.base.write(offset, buffer);
        }
        for (offset, part) in outside(EKS, offset, buffer) {
            self.base.write(offset, part)?;
        }
        Ok(())
    }

    forward_storage_methods!();
}

/// Returns whether the main boot configurations have the key of another boot loader.
#[doc(alias = "DetectBoot0CustomPublicKey")]
pub fn has_custom_public_key(
    storage: &impl Storage,
    is_mariko: bool,
    key: &[u8; PUBLIC_KEY_SIZE],
) -> Result<bool> {
    let key_offset = if is_mariko { 0x10 } else { 0x210 };
    for bct in [0, BCT_SIZE] {
        let mut bytes = [0; 0x400];
        storage.read(bct, &mut bytes)?;
        if bytes[key_offset..][..key.len()] != *key {
            return Ok(false);
        }
    }
    Ok(true)
}
