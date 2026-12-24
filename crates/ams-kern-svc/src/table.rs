// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The functions for the numbers of the supervisor calls.

use ams_common::TargetFirmware;
use ams_kern::exception::CallTable;
use ams_kern::kernel;
use ams_kern_core::capabilities::SvcSet;
use ams_svc::SvcId;
use ams_svc::abi::Registers;

use crate::calls;

type Entry = Option<fn(&mut Registers)>;

mod wrappers_64 {
    ams_svc::call_wrappers!(AARCH64, lp64, crate::table::handlers_64);
}

mod wrappers_32 {
    ams_svc::call_wrappers!(AARCH32, ilp32, crate::table::handlers_32);
}

/// Defines a function for every call that does not work yet, so that the wrappers
/// have one to name. The table has no entry for them.
macro_rules! define_stubs {
    (
        []
        calls { $($id:literal $name:ident $function:ident($($direction:ident $parameter:ident: $type:ty),*) -> $result:ty;)* }
        legacy { $($old_id:literal $old_name:ident $old_function:ident($($old_direction:ident $old_parameter:ident: $old_type:ty),*) -> $old_result:ty;)* }
    ) => {
        $(define_stubs!(@one $function($($direction $type),*) -> $result);)*
        $(define_stubs!(@one $old_function($($old_direction $old_type),*) -> $old_result);)*
    };
    (@one $function:ident($($direction:ident $type:ty),*) -> $result:ty) => {
        #[allow(dead_code)]
        pub fn $function($(_: define_stubs!(@type $direction $type)),*) -> $result {
            unreachable!("the table has no such call");
        }
    };
    (@type out $type:ty) => { &mut $type };
    (@type $direction:ident $type:ty) => { $type };
}

mod stubs_64 {
    #[allow(unused_imports)]
    use ams_svc::{aarch64::ThreadContext, lp64::*, *};
    ams_svc::for_each_call!([define_stubs]);
}

mod stubs_32 {
    #[allow(unused_imports)]
    use ams_svc::{aarch64::ThreadContext, ilp32::*, *};
    ams_svc::for_each_call!([define_stubs]);
}

macro_rules! missing_calls {
    ([$($name:ident $function:ident,)*] [$($other:ident,)*]) => {
        pub(crate) const MISSING: &[SvcId] = &[$(SvcId::$name),*];

        mod handlers_64 {
            pub use super::stubs_64::{$($function,)* $($other,)*};
            pub use crate::calls::*;
        }

        mod handlers_32 {
            pub use super::stubs_32::{$($function,)* $($other,)*};
            pub use crate::calls::*;
        }
    };
}

missing_calls! {
    [
        MapSharedMemory map_shared_memory,
        UnmapSharedMemory unmap_shared_memory,
        CreateTransferMemory create_transfer_memory,
        CreateIoPool create_io_pool,
        CreateIoRegion create_io_region,
        MapIoRegion map_io_region,
        UnmapIoRegion unmap_io_region,
        CreateCodeMemory create_code_memory,
        ControlCodeMemory control_code_memory,
        SleepSystem sleep_system,
        CreateSharedMemory create_shared_memory,
        MapTransferMemory map_transfer_memory,
        UnmapTransferMemory unmap_transfer_memory,
        CreateDeviceAddressSpace create_device_address_space,
        AttachDeviceAddressSpace attach_device_address_space,
        DetachDeviceAddressSpace detach_device_address_space,
        MapDeviceAddressSpaceByForce map_device_address_space_by_force,
        MapDeviceAddressSpaceAligned map_device_address_space_aligned,
        UnmapDeviceAddressSpace unmap_device_address_space,
        ReadDebugProcessMemory read_debug_process_memory,
        WriteDebugProcessMemory write_debug_process_memory,
        CallSecureMonitor call_secure_monitor,
    ]
    [
        // They have functions for their registers instead.
        send_sync_request_light,
        reply_and_receive_light,
    ]
}

/// The registers of a 32-bit process are not in the usual order here. The value
/// had 32 bits before 19.0.0, and its upper half came behind the others.
fn wait_for_address_32(registers: &mut Registers) {
    let [
        address,
        kind,
        value,
        timeout,
        timeout_high,
        value_high,
        r6,
        r7,
    ] = *registers;
    *registers = [
        address,
        kind,
        value,
        value_high,
        timeout,
        timeout_high,
        r6,
        r7,
    ];
    wrappers_32::wait_for_address(registers);
}

/// Returns the function for a number that means another call before a firmware.
macro_rules! entry {
    ($old:path, before $firmware:ident, $new:path) => {
        Some(|registers: &mut Registers| {
            if kernel::target_firmware() < TargetFirmware::$firmware {
                $old(registers);
            } else {
                $new(registers);
            }
        })
    };
}

macro_rules! fill {
    (
        [$table:ident $wrappers:ident]
        calls { $($id:literal $name:ident $function:ident($($parameters:tt)*) -> $result:ty;)* }
        legacy { $($legacy:tt)* }
    ) => {
        $($table[$id] = Some($wrappers::$function);)*
    };
}

const fn without_missing(mut table: [Entry; SvcSet::CAPACITY]) -> [Entry; SvcSet::CAPACITY] {
    let mut index = 0;
    while index < MISSING.len() {
        table[MISSING[index] as usize] = None;
        index += 1;
    }
    table
}

/// All supervisor calls.
#[doc(alias = "SvcTable64")]
#[doc(alias = "SvcTable64From32")]
pub static CALLS: CallTable = {
    let mut calls_64: [Entry; SvcSet::CAPACITY] = [None; SvcSet::CAPACITY];
    ams_svc::for_each_call!([fill] calls_64 wrappers_64);
    calls_64[SvcId::QueryMemoryMapping as usize] = entry!(wrappers_64::legacy_query_io_mapping, before V10_0_0, wrappers_64::query_memory_mapping);
    calls_64[SvcId::GetDebugFutureThreadInfo as usize] = entry!(wrappers_64::legacy_get_future_thread_info, before V6_0_0, wrappers_64::get_debug_future_thread_info);
    calls_64[SvcId::ContinueDebugEvent as usize] = entry!(wrappers_64::legacy_continue_debug_event, before V3_0_0, wrappers_64::continue_debug_event);
    let mut calls_32: [Entry; SvcSet::CAPACITY] = [None; SvcSet::CAPACITY];
    ams_svc::for_each_call!([fill] calls_32 wrappers_32);
    calls_32[SvcId::WaitForAddress as usize] = Some(wait_for_address_32);
    calls_32[SvcId::QueryMemoryMapping as usize] = entry!(wrappers_32::legacy_query_io_mapping, before V10_0_0, wrappers_32::query_memory_mapping);
    calls_32[SvcId::GetDebugFutureThreadInfo as usize] = entry!(wrappers_32::legacy_get_future_thread_info, before V6_0_0, wrappers_32::get_debug_future_thread_info);
    calls_32[SvcId::ContinueDebugEvent as usize] = entry!(wrappers_32::legacy_continue_debug_event, before V3_0_0, wrappers_32::continue_debug_event);
    calls_64[SvcId::SendSyncRequestLight as usize] = Some(calls::send_sync_request_light);
    calls_32[SvcId::SendSyncRequestLight as usize] = Some(calls::send_sync_request_light);
    calls_64[SvcId::ReplyAndReceiveLight as usize] = Some(calls::reply_and_receive_light);
    calls_32[SvcId::ReplyAndReceiveLight as usize] = Some(calls::reply_and_receive_light);
    CallTable {
        calls_64: without_missing(calls_64),
        calls_32: without_missing(calls_32),
    }
};
