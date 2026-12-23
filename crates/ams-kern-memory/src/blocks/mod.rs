// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The ranges of memory of a process, and what they are used for.

#![forbid(unsafe_code)]

mod manager;
mod tree;

use core::ops::Deref;

use ams_kern_core::address::{PAGE_SIZE, ProcessAddress};
use ams_kern_core::memory::{Attribute, DisableMerge, Info, Permission, State};

pub(crate) use manager::MAX_SPARE_BLOCKS;
pub use manager::{BlockManager, FreeArea, SpareBlocks};

/// What a lock changes in a block. It gets the new permission, and whether the
/// block is the first and the last one of the range.
#[doc(alias = "MemoryBlockLockFunction")]
pub type LockFunction = fn(&mut MemoryBlock, Permission, bool, bool);

/// What a range is used for, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Properties {
    pub state: State,
    pub permission: Permission,
    pub attribute: Attribute,
}

impl Properties {
    pub const FREE: Self = Self {
        state: State::FREE,
        permission: Permission::empty(),
        attribute: Attribute::empty(),
    };
}

/// The attributes that count something. They do not matter for the question
/// whether a block already is as it should be.
const COUNTED: Attribute = Attribute::IPC_LOCKED.union(Attribute::DEVICE_SHARED);

/// A range of memory with the same properties. Blocks next to each other become
/// one if nothing keeps them separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "KMemoryBlock")]
pub struct MemoryBlock(Info);

impl Deref for MemoryBlock {
    type Target = Info;

    fn deref(&self) -> &Info {
        &self.0
    }
}

fn increment(count: &mut u16) {
    *count = count.checked_add(1).expect("a block has few locks");
}

fn decrement(count: &mut u16) {
    *count = count.checked_sub(1).expect("the block has locks");
}

impl MemoryBlock {
    /// The size of a block in memory. It decides how many of them fit in the memory
    /// that a process reserves for its page table.
    pub(crate) const NODE_SIZE: usize = 0x40;

    pub fn new(address: ProcessAddress, num_pages: usize, properties: &Properties) -> Self {
        Self(Info {
            address,
            size: num_pages * PAGE_SIZE,
            state: properties.state,
            permission: properties.permission,
            attribute: properties.attribute,
            original_permission: Permission::empty(),
            ipc_lock_count: 0,
            device_use_count: 0,
            disable_merge: DisableMerge::empty(),
            ipc_disable_merge_count: 0,
            device_disable_merge_left_count: 0,
            device_disable_merge_right_count: 0,
        })
    }

    pub fn info(&self) -> Info {
        self.0
    }

    #[doc(alias = "HasProperties")]
    fn has(&self, properties: &Properties) -> bool {
        self.state == properties.state
            && self.permission == properties.permission
            && self.attribute | COUNTED == properties.attribute | COUNTED
    }

    #[doc(alias = "CanMergeWith")]
    fn can_merge_with(&self, next: &Self) -> bool {
        self.state == next.state
            && self.permission == next.permission
            && self.original_permission == next.original_permission
            && self.attribute == next.attribute
            && self.ipc_lock_count == next.ipc_lock_count
            && self.device_use_count == next.device_use_count
            && !self.disable_merge.intersects(DisableMerge::ALL_RIGHT)
            && !next.disable_merge.intersects(DisableMerge::ALL_LEFT)
    }

    /// Adds the block after this one.
    #[doc(alias = "Add")]
    fn append(&mut self, next: &Self) {
        debug_assert_eq!(self.end_address(), next.address);
        self.0.size += next.size;
        self.0.disable_merge |= next.disable_merge;
        self.0.device_disable_merge_right_count = next.device_disable_merge_right_count;
    }

    fn update(&mut self, new: &Properties, set: DisableMerge, clear: DisableMerge) {
        debug_assert!(self.original_permission.is_empty());
        debug_assert!(!self.attribute.contains(Attribute::IPC_LOCKED));
        self.0.state = new.state;
        self.0.permission = new.permission;
        self.0.attribute = new.attribute | self.attribute & COUNTED;
        self.0.disable_merge |= set;
        self.0.disable_merge &= !clear;
    }

    /// Cuts off the part before `address`, and returns it.
    fn split(&mut self, address: ProcessAddress) -> Self {
        debug_assert!(self.address < address && address < self.end_address());
        let mut before = *self;
        before.0.size = address - self.address;
        before.0.disable_merge &= DisableMerge::ALL_LEFT;
        before.0.device_disable_merge_right_count = 0;

        self.0.address = address;
        self.0.size -= before.size;
        self.0.disable_merge &= DisableMerge::ALL_RIGHT;
        self.0.ipc_disable_merge_count = 0;
        self.0.device_disable_merge_left_count = 0;
        before
    }

    #[doc(alias = "UpdateDeviceDisableMergeStateForShareLeft")]
    pub fn keep_device_left(&mut self, _: Permission, is_first: bool, _: bool) {
        if is_first {
            self.0.disable_merge |= DisableMerge::DEVICE_LEFT;
            increment(&mut self.0.device_disable_merge_left_count);
        }
    }

    #[doc(alias = "UpdateDeviceDisableMergeStateForShareRight")]
    pub fn keep_device_right(&mut self, _: Permission, _: bool, is_last: bool) {
        if is_last {
            self.0.disable_merge |= DisableMerge::DEVICE_RIGHT;
            increment(&mut self.0.device_disable_merge_right_count);
        }
    }

    /// Keeps a range that a device uses separate from its neighbors.
    #[doc(alias = "UpdateDeviceDisableMergeStateForShare")]
    pub fn keep_device(&mut self, permission: Permission, is_first: bool, is_last: bool) {
        self.keep_device_left(permission, is_first, is_last);
        self.keep_device_right(permission, is_first, is_last);
    }

    /// Makes the block usable by one more device.
    #[doc(alias = "ShareToDevice")]
    pub fn share_with_device(&mut self, permission: Permission, is_first: bool, is_last: bool) {
        debug_assert!(
            self.attribute.contains(Attribute::DEVICE_SHARED) || self.device_use_count == 0
        );
        increment(&mut self.0.device_use_count);
        self.0.attribute |= Attribute::DEVICE_SHARED;
        self.keep_device(permission, is_first, is_last);
    }

    #[doc(alias = "UpdateDeviceDisableMergeStateForUnshareLeft")]
    pub fn release_device_left(&mut self, _: Permission, is_first: bool, _: bool) {
        let mut count = self.device_disable_merge_left_count;
        if is_first {
            if count == 0 {
                return;
            }
            count -= 1;
        }
        count = count.min(self.device_use_count);
        self.0.device_disable_merge_left_count = count;
        if count == 0 {
            self.0.disable_merge &= !DisableMerge::DEVICE_LEFT;
        }
    }

    #[doc(alias = "UpdateDeviceDisableMergeStateForUnshareRight")]
    pub fn release_device_right(&mut self, _: Permission, _: bool, is_last: bool) {
        if is_last {
            decrement(&mut self.0.device_disable_merge_right_count);
            if self.device_disable_merge_right_count == 0 {
                self.0.disable_merge &= !DisableMerge::DEVICE_RIGHT;
            }
        }
    }

    /// Reverses [`MemoryBlock::keep_device`].
    #[doc(alias = "UpdateDeviceDisableMergeStateForUnshare")]
    pub fn release_device(&mut self, permission: Permission, is_first: bool, is_last: bool) {
        self.release_device_left(permission, is_first, is_last);
        self.release_device_right(permission, is_first, is_last);
    }

    fn end_device_use(&mut self) {
        debug_assert!(self.attribute.contains(Attribute::DEVICE_SHARED));
        decrement(&mut self.0.device_use_count);
        if self.device_use_count == 0 {
            self.0.attribute &= !Attribute::DEVICE_SHARED;
        }
    }

    /// Reverses [`MemoryBlock::share_with_device`].
    #[doc(alias = "UnshareToDevice")]
    pub fn unshare_with_device(&mut self, permission: Permission, is_first: bool, is_last: bool) {
        self.end_device_use();
        self.release_device(permission, is_first, is_last);
    }

    /// Does the same without a change of what is before the block.
    #[doc(alias = "UnshareToDeviceRight")]
    pub fn unshare_with_device_right(
        &mut self,
        permission: Permission,
        is_first: bool,
        is_last: bool,
    ) {
        self.end_device_use();
        self.release_device_right(permission, is_first, is_last);
    }

    /// Lends the block to another process, and keeps only `permission`.
    #[doc(alias = "LockForIpc")]
    pub fn lock_for_ipc(&mut self, permission: Permission, is_first: bool, _: bool) {
        debug_assert!(self.attribute.contains(Attribute::IPC_LOCKED) || self.ipc_lock_count == 0);
        increment(&mut self.0.ipc_lock_count);
        if self.ipc_lock_count == 1 {
            debug_assert!(self.original_permission.is_empty());
            debug_assert!((self.permission | Permission::NOT_MAPPED).contains(permission));
            debug_assert!(
                !self.permission.contains(Permission::USER_EXECUTE)
                    || permission == Permission::USER_READ
            );
            let mask = Permission::IPC_LOCK_CHANGE_MASK;
            self.0.original_permission = self.permission;
            self.0.permission = permission & mask | self.permission & !mask;
        }
        self.0.attribute |= Attribute::IPC_LOCKED;
        if is_first {
            self.0.disable_merge |= DisableMerge::IPC_LEFT;
            increment(&mut self.0.ipc_disable_merge_count);
        }
    }

    /// Reverses [`MemoryBlock::lock_for_ipc`].
    #[doc(alias = "UnlockForIpc")]
    pub fn unlock_for_ipc(&mut self, _: Permission, is_first: bool, _: bool) {
        debug_assert!(self.attribute.contains(Attribute::IPC_LOCKED));
        decrement(&mut self.0.ipc_lock_count);
        if self.ipc_lock_count == 0 {
            debug_assert!(!self.original_permission.is_empty());
            self.0.permission = self.original_permission;
            self.0.original_permission = Permission::empty();
            self.0.attribute &= !Attribute::IPC_LOCKED;
        }
        if is_first {
            decrement(&mut self.0.ipc_disable_merge_count);
            if self.ipc_disable_merge_count == 0 {
                self.0.disable_merge &= !DisableMerge::IPC_LEFT;
            }
        }
    }
}
