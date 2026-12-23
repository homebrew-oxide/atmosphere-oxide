// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_crypto::Digest;
use ams_fs::BisPartitionId;
use ams_ncm_types::{ContentMetaKey, ContentMetaType, SystemDataId};
use ams_results::{Result, updater};

use crate::images::{
    BCT_NORMAL_MAIN, BCT_SAFE_MAIN, BCT_SAVE, EKS, PACKAGE2, Partition, Region, SECTOR_SIZE,
};
use crate::package::Package;
use crate::{
    BCT_PUBLIC_KEY_SIZE, BCT_SIZE, BootImageUpdateType, BootModeType, EKS_BLOB_SIZE,
    EKS_ENTRY_SIZE, EKS_SIZE, Platform, Sha256,
};

const WORK_BUFFER_ALIGNMENT: usize = 0x1000;

/// The updater does not look at more packages than this.
const MAX_CONTENT_METAS: usize = 0x40;

const BCT_EKS_OFFSET: usize = 0x450;
const BCT_VERSION_OFFSET: usize = 0x2330;
const BCT_VERSION_MAX: usize = 0x20;

impl BootImageUpdateType {
    const fn bct_public_key_offset(self) -> usize {
        match self {
            Self::Erista => 0x210,
            Self::Mariko => 0x10,
        }
    }

    const fn has_eks(self) -> bool {
        matches!(self, Self::Erista)
    }

    /// Whether an invalid public key makes the console start in recovery mode.
    const fn has_auto_rcm(self) -> bool {
        matches!(self, Self::Erista)
    }
}

/// The images that did not match the package and are new now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Repaired {
    pub normal: bool,
    pub safe: bool,
}

/// Checks and updates the boot images.
pub struct Updater<'a, P> {
    platform: P,
    update_type: BootImageUpdateType,
    custom_public_key: &'a [u8; BCT_PUBLIC_KEY_SIZE],
    work: &'a mut [u8],
}

impl<P> fmt::Debug for Updater<'_, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Updater")
            .field("update_type", &self.update_type)
            .finish_non_exhaustive()
    }
}

impl<'a, P: Platform> Updater<'a, P> {
    /// `work` has to start at a page. It needs at least 0x8000 bytes and only whole sectors of
    /// 0x200 bytes.
    ///
    /// With `custom_public_key` in the main boot configurations of both modes, these stay as they
    /// are.
    #[doc(alias = "ValidateWorkBuffer")]
    pub fn new(
        platform: P,
        update_type: BootImageUpdateType,
        custom_public_key: &'a [u8; BCT_PUBLIC_KEY_SIZE],
        work: &'a mut [u8],
    ) -> Result<Self> {
        if work.len() < BCT_SIZE + EKS_SIZE {
            return Err(updater::TOO_SMALL_WORK_BUFFER);
        }
        let is_aligned = work.as_ptr().addr().is_multiple_of(WORK_BUFFER_ALIGNMENT);
        if !is_aligned || !work.len().is_multiple_of(SECTOR_SIZE) {
            return Err(updater::NOT_ALIGNED_WORK_BUFFER);
        }
        Ok(Self {
            platform,
            update_type,
            custom_public_key,
            work,
        })
    }

    /// Finds the installed package for a mode, preferably the one for consoles with exFAT.
    #[doc(alias = "GetBootImagePackageId")]
    pub fn boot_image_package_id(&mut self, mode: BootModeType) -> Result<SystemDataId> {
        let content_type = match mode {
            BootModeType::Normal => ContentMetaType::BOOT_IMAGE_PACKAGE,
            BootModeType::Safe => ContentMetaType::BOOT_IMAGE_PACKAGE_SAFE,
        };
        let keys = &mut self.work[..MAX_CONTENT_METAS * size_of::<ContentMetaKey>()];
        let keys: &mut [ContentMetaKey] = bytemuck::cast_slice_mut(keys);
        let total = self.platform.list_content_metas(content_type, keys)?;
        let keys = &keys[..total.min(MAX_CONTENT_METAS)];
        let Some(first) = keys.first() else {
            return Err(updater::BOOT_IMAGE_PACKAGE_NOT_FOUND);
        };
        if total > 1 {
            for key in keys {
                if self.platform.includes_exfat_driver(key)? {
                    return Ok(SystemDataId(key.id));
                }
            }
        }
        Ok(SystemDataId(first.id))
    }

    /// Lets the next [`verify_and_repair`](Self::verify_and_repair) check a mode.
    #[doc(alias = "MarkVerifyingRequired")]
    pub fn mark_verifying_required(&mut self, mode: BootModeType) -> Result {
        self.set_verification_needed(mode, true)
    }

    #[doc(alias = "MarkVerified")]
    pub fn mark_verified(&mut self, mode: BootModeType) -> Result {
        self.set_verification_needed(mode, false)
    }

    /// Checks the images of the modes that are marked, and replaces them if they are not right.
    ///
    /// A mode without a package counts as checked, but stays marked.
    #[doc(alias = "VerifyBootImagesAndRepairIfNeeded")]
    pub fn verify_and_repair(&mut self) -> Result<Repaired> {
        self.open_boot0()?.read(BCT_SAVE, self.work)?;
        let is_needed = |mode| self.work[flag_offset(mode)] != 0;
        let (normal, safe) = (
            is_needed(BootModeType::Normal),
            is_needed(BootModeType::Safe),
        );

        let mut repaired = Repaired::default();
        if normal {
            repaired.normal = self.verify_and_repair_mode(BootModeType::Normal)?;
        }
        if safe {
            repaired.safe = self.verify_and_repair_mode(BootModeType::Safe)?;
        }
        Ok(repaired)
    }

    /// Returns whether the images were replaced.
    fn verify_and_repair_mode(&mut self, mode: BootModeType) -> Result<bool> {
        let result = self.boot_image_package_id(mode).and_then(|id| {
            let is_repaired = match self.verify(id, mode) {
                Err(updater::NEEDS_REPAIR_BOOT_IMAGES) => {
                    self.update_from_package(id, mode)?;
                    true
                }
                result => {
                    result?;
                    false
                }
            };
            self.mark_verified(mode)?;
            Ok(is_repaired)
        });
        match result {
            Err(updater::BOOT_IMAGE_PACKAGE_NOT_FOUND) => Ok(false),
            result => result,
        }
    }

    /// Replaces the images of a mode.
    #[doc(alias = "UpdateBootImagesFromPackage")]
    pub fn update_from_package(&mut self, id: SystemDataId, mode: BootModeType) -> Result {
        let package = Package::open(&self.platform, id, self.update_type)?;
        let layout = mode.layout();
        let boot0 = self.open_boot0()?;
        let package1 = Partition::open(&self.platform, layout.package1_partition)?;
        let has_custom_key = self.has_custom_public_key(&boot0)?;

        package1.clear(layout.package1.sub, self.work)?;
        package1.write_image(layout.package1.sub, package.package1()?, self.work)?;
        self.write_package2(&package, layout.package2_partitions.sub)?;

        self.read_bct(&package, &boot0)?;
        let keeps_public_key =
            self.update_type.has_auto_rcm() && !self.platform.is_rcm_bug_patched();
        let main = (!has_custom_key).then_some(layout.bct.main);
        for region in [Some(layout.bct.sub), main].into_iter().flatten() {
            if keeps_public_key {
                self.keep_public_key(&boot0, region)?;
            }
            boot0.write(region, &self.work[..BCT_SIZE])?;
        }

        self.write_package2(&package, layout.package2_partitions.main)?;
        package1.clear(layout.package1.main, self.work)?;
        package1.write_image(layout.package1.main, package.package1()?, self.work)
    }

    /// Compares the images of a mode with a package.
    #[doc(alias = "VerifyBootImages")]
    fn verify(&mut self, id: SystemDataId, mode: BootModeType) -> Result {
        let package = Package::open(&self.platform, id, self.update_type)?;
        let layout = mode.layout();
        let boot0 = self.open_boot0()?;
        let package1 = Partition::open(&self.platform, layout.package1_partition)?;
        let has_custom_key = self.has_custom_public_key(&boot0)?;

        let main = (!has_custom_key).then_some(layout.bct.main);
        for region in [main, Some(layout.bct.sub)].into_iter().flatten() {
            let actual = boot0.hash(region, BCT_SIZE, self.work)?;
            self.read_bct(&package, &boot0)?;
            if self.update_type.has_auto_rcm() {
                self.keep_public_key(&boot0, region)?;
            }
            check_hash(actual, Sha256::digest(&self.work[..BCT_SIZE]))?;
        }

        let (size, expected) = package.package1()?.hash(self.work)?;
        for region in [layout.package1.main, layout.package1.sub] {
            check_hash(package1.hash(region, size, self.work)?, expected)?;
        }

        let (size, expected) = package.package2()?.hash(self.work)?;
        let partitions = layout.package2_partitions;
        for id in [partitions.main, partitions.sub] {
            let partition = Partition::open(&self.platform, id)?;
            check_hash(partition.hash(PACKAGE2, size, self.work)?, expected)?;
        }
        Ok(())
    }

    fn open_boot0(&self) -> Result<Partition> {
        Partition::open(&self.platform, BisPartitionId::BOOT_PARTITION_1_ROOT)
    }

    fn write_package2(&mut self, package: &Package, partition: BisPartitionId) -> Result {
        let partition = Partition::open(&self.platform, partition)?;
        partition.write_image(PACKAGE2, package.package2()?, self.work)
    }

    /// Reads the boot configuration of the package to the start of the work buffer, and adds the
    /// encrypted key block of the console.
    #[doc(alias = "UpdateEks")]
    fn read_bct(&mut self, package: &Package, boot0: &Partition) -> Result {
        let mut image = package.bct()?;
        let (bct, eks) = self.work.split_at_mut(BCT_SIZE);
        bct.fill(0);
        image.read(bct)?;
        if !self.update_type.has_eks() {
            return Ok(());
        }

        boot0.read(EKS, eks)?;
        let version = *bytemuck::from_bytes::<u32>(&bct[BCT_VERSION_OFFSET..][..4]) as usize;
        if version > BCT_VERSION_MAX {
            return Err(updater::INVALID_BOOT_IMAGE_PACKAGE);
        }
        let entry = &eks[version.saturating_sub(1) * EKS_ENTRY_SIZE..];
        bct[BCT_EKS_OFFSET..][..EKS_BLOB_SIZE].copy_from_slice(&entry[..EKS_BLOB_SIZE]);
        Ok(())
    }

    /// Takes over the public key from the storage into the boot configuration at the start of the
    /// work buffer.
    #[doc(alias = "PreserveAutoRcm")]
    fn keep_public_key(&mut self, boot0: &Partition, region: Region) -> Result {
        let (bct, old) = self.work.split_at_mut(BCT_SIZE);
        boot0.read(region, old)?;
        let offset = self.update_type.bct_public_key_offset();
        let key = offset..offset + BCT_PUBLIC_KEY_SIZE;
        bct[key.clone()].copy_from_slice(&old[key]);
        Ok(())
    }

    #[doc(alias = "DetectCustomPublicKey")]
    fn has_custom_public_key(&mut self, boot0: &Partition) -> Result<bool> {
        for region in [BCT_NORMAL_MAIN, BCT_SAFE_MAIN] {
            boot0.read(region, self.work)?;
            let key = &self.work[self.update_type.bct_public_key_offset()..];
            if !key.starts_with(self.custom_public_key) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn set_verification_needed(&mut self, mode: BootModeType, is_needed: bool) -> Result {
        let boot0 = self.open_boot0()?;
        boot0.read(BCT_SAVE, self.work)?;
        self.work[flag_offset(mode)] = is_needed.into();
        boot0.write(BCT_SAVE, &self.work[..BCT_SIZE])
    }
}

#[doc(alias = "GetVerificationFlagOffset")]
const fn flag_offset(mode: BootModeType) -> usize {
    match mode {
        BootModeType::Normal => 0,
        BootModeType::Safe => 1,
    }
}

#[doc(alias = "CompareHash")]
fn check_hash(actual: [u8; 32], expected: [u8; 32]) -> Result {
    match actual == expected {
        true => Ok(()),
        false => Err(updater::NEEDS_REPAIR_BOOT_IMAGES),
    }
}
