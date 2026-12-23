// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Types that both ABIs share.

use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};

use ams_util::MIB;

use crate::Handle;

pub const HEAP_SIZE_ALIGNMENT: usize = 2 * MIB;

/// Any core can be the ideal core of a thread.
pub const IDEAL_CORE_DONT_CARE: i32 = -1;
/// The ideal core of a thread is the one of the process.
pub const IDEAL_CORE_USE_PROCESS_VALUE: i32 = -2;
/// The ideal core of a thread stays the same.
pub const IDEAL_CORE_NO_UPDATE: i32 = -3;

pub const LOWEST_THREAD_PRIORITY: i32 = 63;
pub const HIGHEST_THREAD_PRIORITY: i32 = 0;
pub const SYSTEM_THREAD_PRIORITY_HIGHEST: i32 = 16;

/// Declares an integer with named values. Unlike an enum it can hold values
/// without a name, so it is safe to take one from the other side of a call.
macro_rules! open_enums {
    ($($(#[$meta:meta])* pub struct $name:ident($type:ty) { $($(#[$value_meta:meta])* $value:ident = $number:expr,)+ })+) => {$(
        $(#[$meta])*
        #[derive(
            Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, bytemuck::Pod, bytemuck::Zeroable,
        )]
        #[repr(transparent)]
        pub struct $name(pub $type);

        impl $name {
            $($(#[$value_meta])* pub const $value: Self = Self($number);)+
        }

        impl core::fmt::Debug for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                match *self {
                    $(Self::$value => f.write_str(stringify!($value)),)+
                    Self(value) => write!(f, concat!(stringify!($name), "({:#x})"), value),
                }
            }
        }
    )+};
}

pub(crate) use open_enums;

open_enums! {
    /// The use of a range of memory.
    pub struct MemoryState(u32) {
        FREE = 0x00,
        IO = 0x01,
        STATIC = 0x02,
        CODE = 0x03,
        CODE_DATA = 0x04,
        NORMAL = 0x05,
        SHARED = 0x06,
        ALIAS = 0x07,
        ALIAS_CODE = 0x08,
        ALIAS_CODE_DATA = 0x09,
        IPC = 0x0A,
        STACK = 0x0B,
        THREAD_LOCAL = 0x0C,
        TRANSFERED = 0x0D,
        SHARED_TRANSFERED = 0x0E,
        SHARED_CODE = 0x0F,
        INACCESSIBLE = 0x10,
        NON_SECURE_IPC = 0x11,
        NON_DEVICE_IPC = 0x12,
        KERNEL = 0x13,
        GENERATED_CODE = 0x14,
        CODE_OUT = 0x15,
        COVERAGE = 0x16,
        INSECURE = 0x17,
        SHADOW_STACK = 0x1A,
    }

    /// How the kernel maps an I/O region.
    pub struct MemoryMapping(u32) {
        IO_REGISTER = 0,
        UNCACHED = 1,
        MEMORY = 2,
    }

    /// A kind of memory region that the boot loader passes to the kernel.
    pub struct MemoryRegionType(u32) {
        NONE = 0,
        KERNEL_TRACE_BUFFER = 1,
        ON_MEMORY_BOOT_IMAGE = 2,
        DTB = 3,
    }

    /// A value that `GetInfo` returns.
    pub struct InfoType(u32) {
        CORE_MASK = 0,
        PRIORITY_MASK = 1,
        ALIAS_REGION_ADDRESS = 2,
        ALIAS_REGION_SIZE = 3,
        HEAP_REGION_ADDRESS = 4,
        HEAP_REGION_SIZE = 5,
        TOTAL_MEMORY_SIZE = 6,
        USED_MEMORY_SIZE = 7,
        DEBUGGER_ATTACHED = 8,
        RESOURCE_LIMIT = 9,
        IDLE_TICK_COUNT = 10,
        RANDOM_ENTROPY = 11,
        ASLR_REGION_ADDRESS = 12,
        ASLR_REGION_SIZE = 13,
        STACK_REGION_ADDRESS = 14,
        STACK_REGION_SIZE = 15,
        SYSTEM_RESOURCE_SIZE_TOTAL = 16,
        SYSTEM_RESOURCE_SIZE_USED = 17,
        PROGRAM_ID = 18,
        INITIAL_PROCESS_ID_RANGE = 19,
        USER_EXCEPTION_CONTEXT_ADDRESS = 20,
        TOTAL_NON_SYSTEM_MEMORY_SIZE = 21,
        USED_NON_SYSTEM_MEMORY_SIZE = 22,
        IS_APPLICATION = 23,
        FREE_THREAD_COUNT = 24,
        THREAD_TICK_COUNT = 25,
        IS_SVC_PERMITTED = 26,
        IO_REGION_HINT = 27,
        ALIAS_REGION_EXTRA_SIZE = 28,
        REMOTE_REGION_ADDRESS = 29,
        REMOTE_REGION_SIZE = 30,
        REMOTE_MEMORY_SIZE = 31,
        REMOTE_MEMORY_USAGE_MAX = 32,
        ALLOCATE_ALIGNMENT = 33,
        TRANSFER_MEMORY_HINT = 34,
        ADDRESS_SPACE_SIZE = 36,
        SHADOW_STACK_REGION_ADDRESS = 37,
        SHADOW_STACK_REGION_SIZE = 38,
        MESOSPHERE_META = 65000,
        MESOSPHERE_CURRENT_PROCESS = 65001,
    }

    /// The core for [`InfoType::IDLE_TICK_COUNT`] and [`InfoType::THREAD_TICK_COUNT`].
    pub struct TickCountInfo(u64) {
        CORE0 = 0,
        CORE1 = 1,
        CORE2 = 2,
        CORE3 = 3,
        TOTAL = i64::MAX as u64,
    }

    /// A value of [`InfoType::MESOSPHERE_META`].
    pub struct MesosphereMetaInfo(u64) {
        KERNEL_VERSION = 0,
        IS_KTRACE_ENABLED = 1,
        IS_SINGLE_STEP_ENABLED = 2,
    }

    /// A value that `GetSystemInfo` returns.
    pub struct SystemInfoType(u32) {
        TOTAL_PHYSICAL_MEMORY_SIZE = 0,
        USED_PHYSICAL_MEMORY_SIZE = 1,
        INITIAL_PROCESS_ID_RANGE = 2,
    }

    /// An end of [`SystemInfoType::INITIAL_PROCESS_ID_RANGE`].
    pub struct InitialProcessIdRangeInfo(u64) {
        MINIMUM = 0,
        MAXIMUM = 1,
    }

    /// A memory pool for the physical memory sizes in [`SystemInfoType`].
    pub struct PhysicalMemorySystemInfo(u64) {
        APPLICATION = 0,
        APPLET = 1,
        SYSTEM = 2,
        SYSTEM_UNSAFE = 3,
    }

    /// A resource that a resource limit counts.
    pub struct LimitableResource(u32) {
        PHYSICAL_MEMORY_MAX = 0,
        THREAD_COUNT_MAX = 1,
        EVENT_COUNT_MAX = 2,
        TRANSFER_MEMORY_COUNT_MAX = 3,
        SESSION_COUNT_MAX = 4,
    }

    /// An operation of `ControlCodeMemory`.
    pub struct CodeMemoryOperation(u32) {
        MAP = 0,
        MAP_TO_OWNER = 1,
        UNMAP = 2,
        UNMAP_FROM_OWNER = 3,
    }

    /// What `SignalToAddress` does with the value.
    pub struct SignalType(u32) {
        SIGNAL = 0,
        SIGNAL_AND_INCREMENT_IF_EQUAL = 1,
        SIGNAL_AND_MODIFY_BY_WAITING_COUNT_IF_EQUAL = 2,
    }

    /// What `WaitForAddress` does with the value.
    pub struct ArbitrationType(u32) {
        WAIT_IF_LESS_THAN = 0,
        DECREMENT_AND_WAIT_IF_LESS_THAN = 1,
        WAIT_IF_EQUAL = 2,
        WAIT_IF_EQUAL_64 = 3,
    }

    /// A time for `SleepThread` that yields instead.
    pub struct YieldType(i64) {
        WITHOUT_CORE_MIGRATION = 0,
        WITH_CORE_MIGRATION = -1,
        TO_ANY_THREAD = -2,
    }

    /// What triggers an interrupt.
    pub struct InterruptType(u32) {
        EDGE = 0,
        LEVEL = 1,
    }

    /// The state of a thread in [`DebugThreadParam::STATE`].
    pub struct ThreadState(u32) {
        WAITING = 0,
        RUNNING = 1,
        TERMINATED = 4,
        INITIALIZING = 5,
    }

    /// Why a thread ended.
    pub struct ThreadExitReason(u32) {
        EXIT_THREAD = 0,
        TERMINATE_THREAD = 1,
        EXIT_PROCESS = 2,
        TERMINATE_PROCESS = 3,
    }

    /// Whether a thread may run.
    pub struct ThreadActivity(u32) {
        RUNNABLE = 0,
        PAUSED = 1,
    }

    /// A value that `GetProcessInfo` returns.
    pub struct ProcessInfoType(u32) {
        PROCESS_STATE = 0,
        UNKNOWN1 = 1,
    }

    /// The state of a process.
    pub struct ProcessState(u32) {
        CREATED = 0,
        CREATED_ATTACHED = 1,
        RUNNING = 2,
        CRASHED = 3,
        RUNNING_ATTACHED = 4,
        TERMINATING = 5,
        TERMINATED = 6,
        DEBUG_BREAK = 7,
    }

    /// Why a process ended.
    pub struct ProcessExitReason(u32) {
        EXIT_PROCESS = 0,
        TERMINATE_PROCESS = 1,
        EXCEPTION = 2,
    }

    /// Whether a process may run.
    pub struct ProcessActivity(u32) {
        RUNNABLE = 0,
        PAUSED = 1,
    }

    /// What a debug event reports.
    pub struct DebugEvent(u32) {
        CREATE_PROCESS = 0,
        CREATE_THREAD = 1,
        EXIT_PROCESS = 2,
        EXIT_THREAD = 3,
        EXCEPTION = 4,
    }

    /// A value that `GetDebugThreadParam` returns.
    pub struct DebugThreadParam(u32) {
        PRIORITY = 0,
        STATE = 1,
        IDEAL_CORE = 2,
        CURRENT_CORE = 3,
        AFFINITY_MASK = 4,
        UNKNOWN5 = 5,
    }

    /// The exception in a debug event.
    pub struct DebugException(u32) {
        UNDEFINED_INSTRUCTION = 0,
        INSTRUCTION_ABORT = 1,
        DATA_ABORT = 2,
        ALIGNMENT_FAULT = 3,
        DEBUGGER_ATTACHED = 4,
        BREAK_POINT = 5,
        USER_BREAK = 6,
        DEBUGGER_BREAK = 7,
        UNDEFINED_SYSTEM_CALL = 8,
        MEMORY_SYSTEM_ERROR = 9,
    }

    /// The exception that a user mode handler gets.
    pub struct ExceptionType(u32) {
        INIT = 0x000,
        INSTRUCTION_ABORT = 0x100,
        DATA_ABORT = 0x101,
        UNALIGNED_INSTRUCTION = 0x102,
        UNALIGNED_DATA = 0x103,
        UNDEFINED_INSTRUCTION = 0x104,
        EXCEPTION_INSTRUCTION = 0x105,
        MEMORY_SYSTEM_ERROR = 0x106,
        FPU_EXCEPTION = 0x200,
        INVALID_SYSTEM_CALL = 0x301,
        SYSTEM_CALL_BREAK = 0x302,
        ATMOSPHERE_STD_ABORT = 0xFFE,
    }

    /// Why a program called `Break`.
    pub struct BreakReason(u32) {
        PANIC = 0,
        ASSERT = 1,
        USER = 2,
        PRE_LOAD_DLL = 3,
        POST_LOAD_DLL = 4,
        PRE_UNLOAD_DLL = 5,
        POST_UNLOAD_DLL = 6,
        CPP_EXCEPTION = 7,
        NOTIFICATION_ONLY_FLAG = 0x80000000,
    }

    /// What `KernelDebug` prints or does.
    pub struct KernelDebugType(u32) {
        THREAD = 0,
        THREAD_CALL_STACK = 1,
        KERNEL_OBJECT = 2,
        HANDLE = 3,
        MEMORY = 4,
        PAGE_TABLE = 5,
        CPU_UTILIZATION = 6,
        PROCESS = 7,
        SUSPEND_PROCESS = 8,
        RESUME_PROCESS = 9,
        PORT = 10,
    }

    /// Whether the kernel writes a trace.
    pub struct KernelTraceState(u32) {
        DISABLED = 0,
        ENABLED = 1,
    }

    /// The kind of a hardware break point.
    pub struct BreakPointType(u32) {
        HARDWARE_INSTRUCTION = 0,
        HARDWARE_DATA = 1,
    }

    /// A break point (`I`) or watch point (`D`) register.
    pub struct HardwareBreakPointRegisterName(u32) {
        I0 = 0,
        I1 = 1,
        I2 = 2,
        I3 = 3,
        I4 = 4,
        I5 = 5,
        I6 = 6,
        I7 = 7,
        I8 = 8,
        I9 = 9,
        I10 = 10,
        I11 = 11,
        I12 = 12,
        I13 = 13,
        I14 = 14,
        I15 = 15,
        D0 = 16,
        D1 = 17,
        D2 = 18,
        D3 = 19,
        D4 = 20,
        D5 = 21,
        D6 = 22,
        D7 = 23,
        D8 = 24,
        D9 = 25,
        D10 = 26,
        D11 = 27,
        D12 = 28,
        D13 = 29,
        D14 = 30,
        D15 = 31,
    }

}

impl MemoryRegionType {
    pub const COUNT: usize = 4;
}

impl LimitableResource {
    pub const COUNT: usize = 5;
}

bitflags! {
    /// The allowed accesses to a range of memory.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct MemoryPermission: u32 {
        const READ = 1 << 0;
        const WRITE = 1 << 1;
        const EXECUTE = 1 << 2;

        const READ_WRITE = Self::READ.bits() | Self::WRITE.bits();
        const READ_EXECUTE = Self::READ.bits() | Self::EXECUTE.bits();

        /// Only for shared memory.
        const DONT_CARE = 1 << 28;
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct MemoryAttribute: u32 {
        const LOCKED = 1 << 0;
        const IPC_LOCKED = 1 << 1;
        const DEVICE_SHARED = 1 << 2;
        const UNCACHED = 1 << 3;
        const PERMISSION_LOCKED = 1 << 4;
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct MapDeviceAddressSpaceFlag: u32 {
        const NOT_IO_REGISTER = 1 << 0;
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct LastThreadInfoFlag: u32 {
        const THREAD_IN_SYSTEM_CALL = 1 << 0;
    }

    /// Why a thread is suspended.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct ThreadSuspend: u32 {
        const DEBUG = 1 << 0;
        const USER = 1 << 1;
    }

    /// The parts of a thread context that a debugger reads or writes.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct ThreadContextFlag: u32 {
        const GENERAL = 1 << 0;
        const CONTROL = 1 << 1;
        const FPU = 1 << 2;
        const FPU_CONTROL = 1 << 3;

        const ALL = 0xF;

        const SET_SINGLE_STEP = 1 << 30;
        const CLEAR_SINGLE_STEP = 1 << 31;
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct ContinueFlag: u32 {
        const EXCEPTION_HANDLED = 1 << 0;
        const ENABLE_EXCEPTION_EVENT = 1 << 1;
        const CONTINUE_ALL = 1 << 2;
        const CONTINUE_OTHERS = 1 << 3;

        #[doc(alias = "ContinueFlag_AllMask")]
        const ALL = 0xF;
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[repr(transparent)]
    pub struct DebugEventFlag: u32 {
        const STOPPED = 1 << 0;
    }

    /// The flags in the parameters of `CreateProcess`.
    ///
    /// The address space and the pool partition are numbers with more than one
    /// bit. Compare them with [`address_space`](Self::address_space) and
    /// [`pool_partition`](Self::pool_partition).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct CreateProcessParameterFlag: u32 {
        const IS_64_BIT = 1 << 0;

        const ADDRESS_SPACE_MASK = 7 << Self::ADDRESS_SPACE_SHIFT;
        const ADDRESS_SPACE_64_BIT_36 = 1 << Self::ADDRESS_SPACE_SHIFT;
        const ADDRESS_SPACE_32_BIT_NO_RESERVED = 2 << Self::ADDRESS_SPACE_SHIFT;
        const ADDRESS_SPACE_64_BIT_39 = 3 << Self::ADDRESS_SPACE_SHIFT;
        const ADDRESS_SPACE_64_BIT_42 = 4 << Self::ADDRESS_SPACE_SHIFT;

        /// Run the JIT debugger if the process crashes.
        const ENABLE_JIT_DEBUG = 1 << 4;
        const ENABLE_ASLR = 1 << 5;
        const IS_APPLICATION = 1 << 6;

        /// Before 5.0.0, where the pool partition is now.
        const DEPRECATED_USE_SECURE_MEMORY = 1 << 7;

        /// Since 5.0.0.
        const POOL_PARTITION_MASK = 0xF << Self::POOL_PARTITION_SHIFT;
        const POOL_PARTITION_APPLET = 1 << Self::POOL_PARTITION_SHIFT;
        const POOL_PARTITION_SYSTEM = 2 << Self::POOL_PARTITION_SHIFT;
        const POOL_PARTITION_SYSTEM_NON_SECURE = 3 << Self::POOL_PARTITION_SHIFT;

        /// Since 7.0.0, only with [`IS_APPLICATION`](Self::IS_APPLICATION).
        const OPTIMIZE_MEMORY_ALLOCATION = 1 << 11;
        /// Since 11.0.0.
        const DISABLE_DEVICE_ADDRESS_SPACE_MERGE = 1 << 12;
        /// Since 18.0.0.
        const ENABLE_ADDRESS_SANITIZER = 1 << 13;
        /// Since 23.0.0.
        const ENABLE_SHADOW_STACK = 1 << 17;
    }
}

impl MemoryPermission {
    pub const NONE: Self = Self::empty();
}

impl CreateProcessParameterFlag {
    pub const ADDRESS_SPACE_SHIFT: u32 = 1;
    pub const ADDRESS_SPACE_32_BIT: Self = Self::empty();

    pub const POOL_PARTITION_SHIFT: u32 = 7;
    pub const POOL_PARTITION_APPLICATION: Self = Self::empty();

    #[must_use]
    pub const fn address_space(self) -> Self {
        self.intersection(Self::ADDRESS_SPACE_MASK)
    }

    #[must_use]
    pub const fn pool_partition(self) -> Self {
        self.intersection(Self::POOL_PARTITION_MASK)
    }
}

ams_util::bit_pack! {
    /// The option for mapping memory into the address space of a device.
    #[derive(PartialEq, Eq)]
    pub struct MapDeviceAddressSpaceOption(u32) {
        permission_bits / with_permission_bits: 0, 16 => u16;
        flag_bits / with_flag_bits: 16, 1 => u8;
        pub reserved / with_reserved: 17, 15 => u16;
    }
}

impl MapDeviceAddressSpaceOption {
    #[doc(alias = "Encode")]
    pub const fn encode(permission: MemoryPermission, flags: MapDeviceAddressSpaceFlag) -> Self {
        Self::new()
            .with_permission_bits(permission.bits() as u16)
            .with_flag_bits(flags.bits() as u8)
    }

    pub const fn permission(self) -> MemoryPermission {
        MemoryPermission::from_bits_retain(self.permission_bits() as u32)
    }

    pub const fn flags(self) -> MapDeviceAddressSpaceFlag {
        MapDeviceAddressSpaceFlag::from_bits_retain(self.flag_bits() as u32)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct PageInfo {
    pub flags: u32,
}

/// The parameters of `CreateProcess`. They are the same in both ABIs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct CreateProcessParameter {
    pub name: [u8; 12],
    pub version: u32,
    pub program_id: u64,
    pub code_address: u64,
    pub code_num_pages: i32,
    pub flags: CreateProcessParameterFlag,
    pub resource_limit: Handle,
    pub system_resource_num_pages: i32,
}

const _: () = assert!(size_of::<CreateProcessParameter>() == 0x30);

/// The result of `QueryMemory`. It is the same in both ABIs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct MemoryInfo {
    pub base_address: u64,
    pub size: u64,
    pub state: MemoryState,
    pub attribute: MemoryAttribute,
    pub permission: MemoryPermission,
    pub ipc_count: u32,
    pub device_count: u32,
    pub padding: u32,
}

const _: () = assert!(size_of::<MemoryInfo>() == 0x28);
