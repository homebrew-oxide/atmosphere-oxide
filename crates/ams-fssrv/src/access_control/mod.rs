// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What programs may do with the services for files.

mod bits;

use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use ams_results::{Result, fs};
use bitflags::bitflags;
use bytemuck::{Pod, Zeroable, pod_read_unaligned};

pub use bits::{AccessControlBits, AccessibilityType, OperationType};

/// The only version of the data that exists.
#[doc(alias = "LatestFsAccessControlInfoVersion")]
const LATEST_VERSION: u8 = 1;

static IS_DEBUG_FLAG_ENABLED: AtomicBool = AtomicBool::new(false);

pub fn is_debug_flag_enabled() -> bool {
    IS_DEBUG_FLAG_ENABLED.load(Ordering::Relaxed)
}

/// Lets programs use [`AccessControlBits::DEBUG`]. Consoles for developers do.
pub fn set_debug_flag_enabled(is_enabled: bool) {
    IS_DEBUG_FLAG_ENABLED.store(is_enabled, Ordering::Relaxed);
}

bitflags! {
    /// Whether a program can read or write something.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Accessibility: u8 {
        #[doc(alias = "CanRead")]
        const READ = 1 << 0;
        #[doc(alias = "CanWrite")]
        const WRITE = 1 << 1;
        const _ = !0;
    }
}

/// A program whose save data another one can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveDataOwnerInfo {
    pub id: u64,
    pub accessibility: Accessibility,
}

/// The start of what a program asks for.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C, packed(4))]
struct AccessControlDataHeader {
    version: u8,
    reserved: [u8; 3],
    flag_bits: u64,
    content_owner_infos_offset: u32,
    content_owner_infos_size: u32,
    save_data_owner_infos_offset: u32,
    save_data_owner_infos_size: u32,
}

const _: () = assert!(size_of::<AccessControlDataHeader>() == 0x1C);

/// The start of what a program may ask for. The IDs of the owners follow.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C, packed(4))]
struct AccessControlDescriptor {
    version: u8,
    content_owner_id_count: u8,
    save_data_owner_id_count: u8,
    reserved: u8,
    flag_bits: u64,
    content_owner_id_min: u64,
    content_owner_id_max: u64,
    save_data_owner_id_min: u64,
    save_data_owner_id_max: u64,
}

const _: () = assert!(size_of::<AccessControlDescriptor>() == 0x2C);

/// Which owners a descriptor allows.
struct AllowedOwners<'a> {
    /// If there are IDs, the range has no meaning.
    ids: &'a [[u8; 8]],
    min: u64,
    max: u64,
}

impl AllowedOwners<'_> {
    fn contains(&self, id: u64) -> bool {
        if !self.ids.is_empty() {
            return self.ids.contains(&id.to_le_bytes());
        }
        (self.min == 0 && self.max == 0) || (self.min..=self.max).contains(&id)
    }
}

/// The permissions of a program.
#[derive(Clone, Debug)]
pub struct AccessControl {
    bits: AccessControlBits,
    content_owners: Vec<u64>,
    save_data_owners: Vec<SaveDataOwnerInfo>,
}

impl AccessControl {
    /// Reads the permissions that both `data` and `descriptor` have.
    ///
    /// Without one of them, or if this version of the data is not known, there are no permissions.
    /// Upstream ends the program where this returns an error.
    pub fn new(data: &[u8], descriptor: &[u8]) -> Result<Self> {
        let mask = match is_debug_flag_enabled() {
            true => AccessControlBits::all(),
            false => AccessControlBits::DEBUG.complement(),
        };
        Self::with_mask(data, descriptor, mask)
    }

    /// Like [`new`](Self::new), but only with the permissions in `mask`.
    pub fn with_mask(data: &[u8], descriptor: &[u8], mask: AccessControlBits) -> Result<Self> {
        let mut access_control = Self {
            bits: AccessControlBits::empty(),
            content_owners: Vec::new(),
            save_data_owners: Vec::new(),
        };
        if data.is_empty() || descriptor.is_empty() {
            return Ok(access_control);
        }

        let (header, _) = split_header::<AccessControlDataHeader>(data)?;
        let (limits, ids) = split_header::<AccessControlDescriptor>(descriptor)?;
        if header.version != limits.version || header.version < LATEST_VERSION {
            return Ok(access_control);
        }
        access_control.bits =
            AccessControlBits::from_bits_retain(header.flag_bits & limits.flag_bits) & mask;

        let (ids, _) = ids.as_chunks();
        let count = usize::from(limits.content_owner_id_count);
        let (content_owner_ids, ids) = ids.split_at_checked(count).ok_or(fs::INVALID_SIZE)?;
        let allowed = AllowedOwners {
            ids: content_owner_ids,
            min: limits.content_owner_id_min,
            max: limits.content_owner_id_max,
        };
        let (_, ids_of_owners) = owners(
            data,
            header.content_owner_infos_offset,
            header.content_owner_infos_size,
            false,
        )?;
        let owners_in_order = ids_of_owners.iter().map(|id| u64::from_le_bytes(*id));
        access_control
            .content_owners
            .try_reserve_exact(ids_of_owners.len())
            .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_NEW)?;
        // Upstream lists the owners from the last one to the first one.
        access_control
            .content_owners
            .extend(owners_in_order.rev().filter(|id| allowed.contains(*id)));

        let count = usize::from(limits.save_data_owner_id_count);
        let allowed = AllowedOwners {
            ids: ids.get(..count).ok_or(fs::INVALID_SIZE)?,
            min: limits.save_data_owner_id_min,
            max: limits.save_data_owner_id_max,
        };
        let (accessibilities, ids_of_owners) = owners(
            data,
            header.save_data_owner_infos_offset,
            header.save_data_owner_infos_size,
            true,
        )?;
        let owners_in_order =
            accessibilities
                .iter()
                .zip(ids_of_owners)
                .map(|(accessibility, id)| SaveDataOwnerInfo {
                    id: u64::from_le_bytes(*id),
                    accessibility: Accessibility::from_bits_retain(*accessibility),
                });
        access_control
            .save_data_owners
            .try_reserve_exact(ids_of_owners.len())
            .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_NEW)?;
        access_control.save_data_owners.extend(
            owners_in_order
                .rev()
                .filter(|owner| allowed.contains(owner.id)),
        );
        Ok(access_control)
    }

    #[doc(alias = "GetRawFlagBits")]
    pub const fn bits(&self) -> AccessControlBits {
        self.bits
    }

    /// Returns the programs whose contents this one can use.
    #[doc(alias("HasContentOwnerId", "ListContentOwnerId"))]
    pub fn content_owners(&self) -> &[u64] {
        &self.content_owners
    }

    /// Returns the programs whose save data this one can use.
    #[doc(alias = "ListSaveDataOwnedId")]
    pub fn save_data_owners(&self) -> &[SaveDataOwnerInfo] {
        &self.save_data_owners
    }

    #[doc(alias = "GetAccessibilitySaveDataOwnedBy")]
    pub fn accessibility_of_save_data_owned_by(&self, owner_id: u64) -> Accessibility {
        (self.save_data_owners.iter())
            .find(|owner| owner.id == owner_id)
            .map(|owner| owner.accessibility)
            .unwrap_or_default()
    }

    #[doc(alias = "GetAccessibilityFor")]
    pub fn accessibility_for(&self, accessibility_type: AccessibilityType) -> Accessibility {
        let (read, write) = accessibility_type.required_bits();
        let mut accessibility = Accessibility::empty();
        accessibility.set(Accessibility::READ, self.bits.intersects(read));
        accessibility.set(Accessibility::WRITE, self.bits.intersects(write));
        if accessibility_type == AccessibilityType::MountRegisteredUpdatePartition
            && !is_debug_flag_enabled()
        {
            return Accessibility::empty();
        }
        accessibility
    }

    pub fn can_call(&self, operation: OperationType) -> bool {
        self.bits.intersects(operation.required_bits())
            && (operation != OperationType::RegisterUpdatePartition || is_debug_flag_enabled())
    }
}

fn split_header<T: Pod>(bytes: &[u8]) -> Result<(T, &[u8])> {
    let (header, rest) = bytes
        .split_at_checked(size_of::<T>())
        .ok_or(fs::INVALID_SIZE)?;
    Ok((pod_read_unaligned(header), rest))
}

/// Returns the accessibilities, if the list has them, and the IDs of a list of owners.
fn owners(
    data: &[u8],
    offset: u32,
    size: u32,
    has_accessibilities: bool,
) -> Result<(&[u8], &[[u8; 8]])> {
    let (offset, size) = (offset as usize, size as usize);
    let list = data
        .get(offset..)
        .and_then(|list| list.get(..size))
        .ok_or(fs::INVALID_SIZE)?;
    if list.is_empty() {
        return Ok((&[], &[]));
    }

    let (count, list) = split_header::<u32>(list)?;
    let count = count as usize;
    let accessibilities_size = if has_accessibilities { count } else { 0 };
    let (accessibilities, ids) = list
        .split_at_checked(accessibilities_size.next_multiple_of(size_of::<u32>()))
        .ok_or(fs::INVALID_SIZE)?;
    match ids.as_chunks() {
        (ids, []) if ids.len() == count => Ok((&accessibilities[..accessibilities_size], ids)),
        _ => Err(fs::INVALID_SIZE),
    }
}
