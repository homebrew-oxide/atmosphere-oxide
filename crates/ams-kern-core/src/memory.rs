// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the kernel knows about a range of memory of a process.
//!
//! The low bits are the values that processes see. The names are meant to be
//! used with the name of the module, as in [`memory::State`](State).

use ams_svc::{MemoryAttribute, MemoryInfo, MemoryPermission, MemoryState};
use bitflags::bitflags;

use crate::address::{PAGE_SIZE, ProcessAddress};

bitflags! {
    /// What a range is used for, and what processes can do with it.
    #[doc(alias = "KMemoryState")]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct State: u32 {
        /// The bits of the state that processes see.
        const MASK = 0xFF;

        const CAN_REPROTECT = 1 << 8;
        const CAN_DEBUG = 1 << 9;
        const CAN_USE_IPC = 1 << 10;
        const CAN_USE_NON_DEVICE_IPC = 1 << 11;
        const CAN_USE_NON_SECURE_IPC = 1 << 12;
        const MAPPED = 1 << 13;
        const IS_CODE = 1 << 14;
        const CAN_ALIAS = 1 << 15;
        const CAN_CODE_ALIAS = 1 << 16;
        const CAN_TRANSFER = 1 << 17;
        const CAN_QUERY_PHYSICAL = 1 << 18;
        const CAN_DEVICE_MAP = 1 << 19;
        const CAN_ALIGNED_DEVICE_MAP = 1 << 20;
        const CAN_IPC_USER_BUFFER = 1 << 21;
        const REFERENCE_COUNTED = 1 << 22;
        const CAN_MAP_PROCESS = 1 << 23;
        const CAN_CHANGE_ATTRIBUTE = 1 << 24;
        const CAN_CODE_MEMORY = 1 << 25;
        const LINEAR_MAPPED = 1 << 26;
        const CAN_PERMISSION_LOCK = 1 << 27;
    }
}

macro_rules! states {
    ($($(#[$meta:meta])* $name:ident = $state:ident $(| $flag:ident)*;)+) => {
        impl State {
            $($(#[$meta])* pub const $name: Self =
                Self::with_flags(MemoryState::$state, Self::empty()$(.union(Self::$flag))*);)+
        }
    };
}

states! {
    FREE = FREE;
    IO_MEMORY = IO | MAPPED | CAN_DEVICE_MAP | CAN_ALIGNED_DEVICE_MAP;
    IO_REGISTER = IO | CAN_DEVICE_MAP | CAN_ALIGNED_DEVICE_MAP;
    STATIC = STATIC | CAN_QUERY_PHYSICAL;
    CODE = CODE | FLAGS_CODE | CAN_MAP_PROCESS;
    CODE_DATA = CODE_DATA | FLAGS_DATA | CAN_MAP_PROCESS | CAN_CODE_MEMORY | CAN_PERMISSION_LOCK;
    NORMAL = NORMAL | FLAGS_DATA | CAN_CODE_MEMORY;
    SHARED = SHARED | MAPPED | REFERENCE_COUNTED | LINEAR_MAPPED;
    ALIAS_CODE = ALIAS_CODE | FLAGS_CODE | CAN_MAP_PROCESS | CAN_CODE_ALIAS;
    ALIAS_CODE_DATA = ALIAS_CODE_DATA | FLAGS_DATA | CAN_MAP_PROCESS | CAN_CODE_ALIAS
        | CAN_CODE_MEMORY | CAN_PERMISSION_LOCK;
    IPC = IPC | FLAGS_MISC | CAN_ALIGNED_DEVICE_MAP | CAN_USE_IPC | CAN_USE_NON_SECURE_IPC
        | CAN_USE_NON_DEVICE_IPC;
    STACK = STACK | FLAGS_MISC | CAN_ALIGNED_DEVICE_MAP | CAN_USE_IPC | CAN_USE_NON_SECURE_IPC
        | CAN_USE_NON_DEVICE_IPC;
    THREAD_LOCAL = THREAD_LOCAL | LINEAR_MAPPED;
    TRANSFERED = TRANSFERED | FLAGS_MISC | CAN_ALIGNED_DEVICE_MAP | CAN_CHANGE_ATTRIBUTE
        | CAN_USE_IPC | CAN_USE_NON_SECURE_IPC | CAN_USE_NON_DEVICE_IPC;
    SHARED_TRANSFERED = SHARED_TRANSFERED | FLAGS_MISC | CAN_ALIGNED_DEVICE_MAP
        | CAN_USE_NON_SECURE_IPC | CAN_USE_NON_DEVICE_IPC;
    SHARED_CODE = SHARED_CODE | MAPPED | REFERENCE_COUNTED | LINEAR_MAPPED
        | CAN_USE_NON_SECURE_IPC | CAN_USE_NON_DEVICE_IPC;
    INACCESSIBLE = INACCESSIBLE;
    NON_SECURE_IPC = NON_SECURE_IPC | FLAGS_MISC | CAN_ALIGNED_DEVICE_MAP
        | CAN_USE_NON_SECURE_IPC | CAN_USE_NON_DEVICE_IPC;
    NON_DEVICE_IPC = NON_DEVICE_IPC | FLAGS_MISC | CAN_USE_NON_DEVICE_IPC;
    KERNEL = KERNEL;
    GENERATED_CODE = GENERATED_CODE | MAPPED | REFERENCE_COUNTED | CAN_DEBUG | LINEAR_MAPPED;
    CODE_OUT = CODE_OUT | MAPPED | REFERENCE_COUNTED | LINEAR_MAPPED;
    COVERAGE = COVERAGE | MAPPED;
    INSECURE = INSECURE | MAPPED | REFERENCE_COUNTED | LINEAR_MAPPED | CAN_CHANGE_ATTRIBUTE
        | CAN_DEVICE_MAP | CAN_ALIGNED_DEVICE_MAP | CAN_QUERY_PHYSICAL | CAN_USE_NON_SECURE_IPC
        | CAN_USE_NON_DEVICE_IPC;
    SHADOW_STACK = SHADOW_STACK;
}

impl State {
    pub const FLAGS_DATA: Self = Self::CAN_REPROTECT
        .union(Self::CAN_USE_IPC)
        .union(Self::CAN_USE_NON_DEVICE_IPC)
        .union(Self::CAN_USE_NON_SECURE_IPC)
        .union(Self::MAPPED)
        .union(Self::CAN_ALIAS)
        .union(Self::CAN_TRANSFER)
        .union(Self::CAN_QUERY_PHYSICAL)
        .union(Self::CAN_DEVICE_MAP)
        .union(Self::CAN_ALIGNED_DEVICE_MAP)
        .union(Self::CAN_IPC_USER_BUFFER)
        .union(Self::REFERENCE_COUNTED)
        .union(Self::CAN_CHANGE_ATTRIBUTE)
        .union(Self::LINEAR_MAPPED);

    pub const FLAGS_CODE: Self = Self::CAN_DEBUG
        .union(Self::CAN_USE_IPC)
        .union(Self::CAN_USE_NON_DEVICE_IPC)
        .union(Self::CAN_USE_NON_SECURE_IPC)
        .union(Self::MAPPED)
        .union(Self::IS_CODE)
        .union(Self::CAN_QUERY_PHYSICAL)
        .union(Self::CAN_DEVICE_MAP)
        .union(Self::CAN_ALIGNED_DEVICE_MAP)
        .union(Self::REFERENCE_COUNTED)
        .union(Self::LINEAR_MAPPED);

    pub const FLAGS_MISC: Self = Self::MAPPED
        .union(Self::REFERENCE_COUNTED)
        .union(Self::CAN_QUERY_PHYSICAL)
        .union(Self::CAN_DEVICE_MAP)
        .union(Self::LINEAR_MAPPED);

    const fn with_flags(state: MemoryState, flags: Self) -> Self {
        Self::from_bits_retain(state.0 | flags.bits())
    }

    /// Returns the state that processes see.
    pub const fn user_state(self) -> MemoryState {
        MemoryState(self.bits() & Self::MASK.bits())
    }
}

bitflags! {
    #[doc(alias = "KMemoryPermission")]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct Permission: u8 {
        const USER_EXECUTE = 1 << 2;

        const KERNEL_READ = 1 << 3;
        const KERNEL_WRITE = 1 << 4;
        const KERNEL_EXECUTE = 1 << 5;
        const NOT_MAPPED = 1 << 6;

        const KERNEL_READ_WRITE = Self::KERNEL_READ.bits() | Self::KERNEL_WRITE.bits();
        const KERNEL_READ_EXECUTE = Self::KERNEL_READ.bits() | Self::KERNEL_EXECUTE.bits();

        /// Reading as a process, which the kernel can always do as well.
        const USER_READ = 1 << 0 | Self::KERNEL_READ.bits();
        /// Writing as a process, which the kernel can always do as well.
        const USER_WRITE = 1 << 1 | Self::KERNEL_WRITE.bits();
        const USER_READ_WRITE = Self::USER_READ.bits() | Self::USER_WRITE.bits();
        const USER_READ_EXECUTE = Self::USER_READ.bits() | Self::USER_EXECUTE.bits();

        /// The bits that processes see.
        const USER_MASK = 0b111;
        /// The bits that lending memory to another process changes.
        const IPC_LOCK_CHANGE_MASK = Self::NOT_MAPPED.bits() | Self::USER_READ_WRITE.bits();
    }
}

impl Permission {
    /// Returns the permissions that processes see.
    pub const fn user_permission(self) -> MemoryPermission {
        MemoryPermission::from_bits_retain((self.bits() & Self::USER_MASK.bits()) as u32)
    }
}

impl From<MemoryPermission> for Permission {
    /// The kernel can always read memory that a process has mapped.
    #[doc(alias = "ConvertToKMemoryPermission")]
    fn from(permission: MemoryPermission) -> Self {
        let user = Self::from_bits_retain(permission.bits() as u8) & Self::USER_MASK;
        let mut result = user | Self::KERNEL_READ;
        result.set(
            Self::KERNEL_WRITE,
            permission.contains(MemoryPermission::WRITE),
        );
        result.set(Self::NOT_MAPPED, permission.is_empty());
        result
    }
}

bitflags! {
    #[doc(alias = "KMemoryAttribute")]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct Attribute: u8 {
        const LOCKED = MemoryAttribute::LOCKED.bits() as u8;
        const IPC_LOCKED = MemoryAttribute::IPC_LOCKED.bits() as u8;
        const DEVICE_SHARED = MemoryAttribute::DEVICE_SHARED.bits() as u8;
        const UNCACHED = MemoryAttribute::UNCACHED.bits() as u8;
        const PERMISSION_LOCKED = MemoryAttribute::PERMISSION_LOCKED.bits() as u8;

        /// The bits that processes can change.
        const SET_MASK = Self::UNCACHED.bits() | Self::PERMISSION_LOCKED.bits();

        const _ = !0;
    }
}

bitflags! {
    /// Which neighbors a range must stay separate from.
    #[doc(alias = "KMemoryBlockDisableMergeAttribute")]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct DisableMerge: u8 {
        const NORMAL = 1 << 0;
        const DEVICE_LEFT = 1 << 1;
        const IPC_LEFT = 1 << 2;
        const LOCKED = 1 << 3;
        const DEVICE_RIGHT = 1 << 5;

        const ALL_LEFT = Self::NORMAL.bits()
            | Self::DEVICE_LEFT.bits()
            | Self::IPC_LEFT.bits()
            | Self::LOCKED.bits();
        const ALL_RIGHT = Self::DEVICE_RIGHT.bits();
    }
}

/// A range of memory with the same properties.
#[doc(alias = "KMemoryInfo")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub address: ProcessAddress,
    pub size: usize,
    pub state: State,
    pub permission: Permission,
    pub attribute: Attribute,
    /// The permission before the range was lent to another process.
    pub original_permission: Permission,
    pub ipc_lock_count: u16,
    pub device_use_count: u16,
    pub disable_merge: DisableMerge,
    pub ipc_disable_merge_count: u16,
    pub device_disable_merge_left_count: u16,
    pub device_disable_merge_right_count: u16,
}

impl Info {
    pub const fn num_pages(&self) -> usize {
        self.size / PAGE_SIZE
    }

    pub fn end_address(&self) -> ProcessAddress {
        self.address + self.size
    }

    pub fn last_address(&self) -> ProcessAddress {
        self.end_address() - 1
    }

    /// Returns what processes see.
    #[doc(alias = "GetSvcMemoryInfo")]
    pub fn user_info(&self) -> MemoryInfo {
        MemoryInfo {
            base_address: self.address.get(),
            size: self.size as u64,
            state: self.state.user_state(),
            attribute: MemoryAttribute::from_bits_retain(self.attribute.bits().into()),
            permission: self.permission.user_permission(),
            ipc_count: self.ipc_lock_count.into(),
            device_count: self.device_use_count.into(),
            padding: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_have_the_known_values() {
        assert_eq!(State::FREE.bits(), 0x0000_0000);
        assert_eq!(State::IO_MEMORY.bits(), 0x0018_2001);
        assert_eq!(State::IO_REGISTER.bits(), 0x0018_0001);
        assert_eq!(State::STATIC.bits(), 0x0004_0002);
        assert_eq!(State::CODE.bits(), 0x04DC_7E03);
        assert_eq!(State::CODE_DATA.bits(), 0x0FFE_BD04);
        assert_eq!(State::NORMAL.bits(), 0x077E_BD05);
        assert_eq!(State::SHARED.bits(), 0x0440_2006);
        assert_eq!(State::ALIAS_CODE.bits(), 0x04DD_7E08);
        assert_eq!(State::ALIAS_CODE_DATA.bits(), 0x0FFF_BD09);
        assert_eq!(State::IPC.bits(), 0x045C_3C0A);
        assert_eq!(State::STACK.bits(), 0x045C_3C0B);
        assert_eq!(State::THREAD_LOCAL.bits(), 0x0400_000C);
        assert_eq!(State::TRANSFERED.bits(), 0x055C_3C0D);
        assert_eq!(State::SHARED_TRANSFERED.bits(), 0x045C_380E);
        assert_eq!(State::SHARED_CODE.bits(), 0x0440_380F);
        assert_eq!(State::INACCESSIBLE.bits(), 0x0000_0010);
        assert_eq!(State::NON_SECURE_IPC.bits(), 0x045C_3811);
        assert_eq!(State::NON_DEVICE_IPC.bits(), 0x044C_2812);
        assert_eq!(State::KERNEL.bits(), 0x0000_0013);
        assert_eq!(State::GENERATED_CODE.bits(), 0x0440_2214);
        assert_eq!(State::CODE_OUT.bits(), 0x0440_2015);
        assert_eq!(State::COVERAGE.bits(), 0x0000_2016);
        assert_eq!(State::INSECURE.bits(), 0x055C_3817);
        assert_eq!(State::SHADOW_STACK.bits(), 0x0000_001A);
    }

    #[test]
    fn permissions_extend_those_of_processes() {
        for (user, kernel) in [
            (MemoryPermission::empty(), 0x48),
            (MemoryPermission::READ, 0x09),
            (MemoryPermission::READ_WRITE, 0x1B),
            (MemoryPermission::READ_EXECUTE, 0x0D),
        ] {
            let permission = Permission::from(user);
            assert_eq!(permission.bits(), kernel);
            assert_eq!(permission.user_permission(), user);
        }
        assert_eq!(Permission::USER_READ_WRITE.bits(), 0x1B);
        assert_eq!(Permission::IPC_LOCK_CHANGE_MASK.bits(), 0x5B);
    }
}
