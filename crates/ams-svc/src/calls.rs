// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// Passes the list of all supervisor calls to a macro.
///
/// The macro is given in brackets, followed by tokens that it gets first:
/// `for_each_call!([my_macro] tokens)` expands to
/// `my_macro! { [tokens] calls { ... } legacy { ... } }`. The calls in
/// `legacy` are the ones that later got a different interface under the same
/// number. An entry looks like this:
///
/// ```text
/// 0x01 SetHeapSize set_heap_size(out out_address: Address, in size: Size) -> Result;
/// ```
///
/// A parameter is `in`, `out`, `in_ptr` or `out_ptr`, as described by
/// [`Direction`](crate::abi::Direction).
#[macro_export]
#[doc(alias = "AMS_SVC_FOREACH_DEFINITION_IMPL")]
#[doc(alias = "AMS_SVC_FOREACH_KERN_DEFINITION")]
#[doc(alias = "AMS_SVC_FOREACH_USER_DEFINITION")]
macro_rules! for_each_call {
    ([$($callback:tt)+] $($tokens:tt)*) => {
        $($callback)+! {
            [$($tokens)*]
            calls {
                0x01 SetHeapSize set_heap_size(out out_address: Address, in size: Size) -> Result;
                0x02 SetMemoryPermission set_memory_permission(
                    in address: Address,
                    in size: Size,
                    in perm: MemoryPermission
                ) -> Result;
                0x03 SetMemoryAttribute set_memory_attribute(
                    in address: Address,
                    in size: Size,
                    in mask: u32,
                    in attr: u32
                ) -> Result;
                0x04 MapMemory map_memory(
                    in dst_address: Address,
                    in src_address: Address,
                    in size: Size
                ) -> Result;
                0x05 UnmapMemory unmap_memory(
                    in dst_address: Address,
                    in src_address: Address,
                    in size: Size
                ) -> Result;
                0x06 QueryMemory query_memory(
                    out_ptr out_memory_info: UserPointerMut<MemoryInfo>,
                    out out_page_info: PageInfo,
                    in address: Address
                ) -> Result;
                0x07 ExitProcess exit_process() -> ();
                0x08 CreateThread create_thread(
                    out out_handle: Handle,
                    in func: ThreadFunc,
                    in arg: Address,
                    in stack_bottom: Address,
                    in priority: i32,
                    in core_id: i32
                ) -> Result;
                0x09 StartThread start_thread(in thread_handle: Handle) -> Result;
                0x0A ExitThread exit_thread() -> ();
                0x0B SleepThread sleep_thread(in ns: i64) -> ();
                0x0C GetThreadPriority get_thread_priority(
                    out out_priority: i32,
                    in thread_handle: Handle
                ) -> Result;
                0x0D SetThreadPriority set_thread_priority(
                    in thread_handle: Handle,
                    in priority: i32
                ) -> Result;
                0x0E GetThreadCoreMask get_thread_core_mask(
                    out out_core_id: i32,
                    out out_affinity_mask: u64,
                    in thread_handle: Handle
                ) -> Result;
                0x0F SetThreadCoreMask set_thread_core_mask(
                    in thread_handle: Handle,
                    in core_id: i32,
                    in affinity_mask: u64
                ) -> Result;
                0x10 GetCurrentProcessorNumber get_current_processor_number() -> i32;
                0x11 SignalEvent signal_event(in event_handle: Handle) -> Result;
                0x12 ClearEvent clear_event(in event_handle: Handle) -> Result;
                0x13 MapSharedMemory map_shared_memory(
                    in shmem_handle: Handle,
                    in address: Address,
                    in size: Size,
                    in map_perm: MemoryPermission
                ) -> Result;
                0x14 UnmapSharedMemory unmap_shared_memory(
                    in shmem_handle: Handle,
                    in address: Address,
                    in size: Size
                ) -> Result;
                0x15 CreateTransferMemory create_transfer_memory(
                    out out_handle: Handle,
                    in address: Address,
                    in size: Size,
                    in map_perm: MemoryPermission
                ) -> Result;
                0x16 CloseHandle close_handle(in handle: Handle) -> Result;
                0x17 ResetSignal reset_signal(in handle: Handle) -> Result;
                0x18 WaitSynchronization wait_synchronization(
                    out out_index: i32,
                    in_ptr handles: UserPointer<Handle>,
                    in num_handles: i32,
                    in timeout_ns: i64
                ) -> Result;
                0x19 CancelSynchronization cancel_synchronization(in handle: Handle) -> Result;
                0x1A ArbitrateLock arbitrate_lock(
                    in thread_handle: Handle,
                    in address: Address,
                    in tag: u32
                ) -> Result;
                0x1B ArbitrateUnlock arbitrate_unlock(in address: Address) -> Result;
                0x1C WaitProcessWideKeyAtomic wait_process_wide_key_atomic(
                    in address: Address,
                    in cv_key: Address,
                    in tag: u32,
                    in timeout_ns: i64
                ) -> Result;
                0x1D SignalProcessWideKey signal_process_wide_key(
                    in cv_key: Address,
                    in count: i32
                ) -> ();
                0x1E GetSystemTick get_system_tick() -> i64;
                0x1F ConnectToNamedPort connect_to_named_port(
                    out out_handle: Handle,
                    in_ptr name: UserPointer<u8>
                ) -> Result;
                0x20 SendSyncRequestLight send_sync_request_light(
                    in session_handle: Handle
                ) -> Result;
                0x21 SendSyncRequest send_sync_request(in session_handle: Handle) -> Result;
                0x22 SendSyncRequestWithUserBuffer send_sync_request_with_user_buffer(
                    in message_buffer: Address,
                    in message_buffer_size: Size,
                    in session_handle: Handle
                ) -> Result;
                0x23 SendAsyncRequestWithUserBuffer send_async_request_with_user_buffer(
                    out out_event_handle: Handle,
                    in message_buffer: Address,
                    in message_buffer_size: Size,
                    in session_handle: Handle
                ) -> Result;
                0x24 GetProcessId get_process_id(
                    out out_process_id: u64,
                    in process_handle: Handle
                ) -> Result;
                0x25 GetThreadId get_thread_id(
                    out out_thread_id: u64,
                    in thread_handle: Handle
                ) -> Result;
                0x26 Break break_(
                    in break_reason: BreakReason,
                    in arg: Address,
                    in size: Size
                ) -> ();
                0x27 OutputDebugString output_debug_string(
                    in_ptr debug_str: UserPointer<u8>,
                    in len: Size
                ) -> Result;
                0x28 ReturnFromException return_from_exception(in result: Result) -> ();
                0x29 GetInfo get_info(
                    out out: u64,
                    in info_type: InfoType,
                    in handle: Handle,
                    in info_subtype: u64
                ) -> Result;
                0x2A FlushEntireDataCache flush_entire_data_cache() -> ();
                0x2B FlushDataCache flush_data_cache(in address: Address, in size: Size) -> Result;
                0x2C MapPhysicalMemory map_physical_memory(
                    in address: Address,
                    in size: Size
                ) -> Result;
                0x2D UnmapPhysicalMemory unmap_physical_memory(
                    in address: Address,
                    in size: Size
                ) -> Result;
                0x2E GetDebugFutureThreadInfo get_debug_future_thread_info(
                    out out_context: LastThreadContext,
                    out thread_id: u64,
                    in debug_handle: Handle,
                    in ns: i64
                ) -> Result;
                0x2F GetLastThreadInfo get_last_thread_info(
                    out out_context: LastThreadContext,
                    out out_tls_address: Address,
                    out out_flags: u32
                ) -> Result;
                0x30 GetResourceLimitLimitValue get_resource_limit_limit_value(
                    out out_limit_value: i64,
                    in resource_limit_handle: Handle,
                    in which: LimitableResource
                ) -> Result;
                0x31 GetResourceLimitCurrentValue get_resource_limit_current_value(
                    out out_current_value: i64,
                    in resource_limit_handle: Handle,
                    in which: LimitableResource
                ) -> Result;
                0x32 SetThreadActivity set_thread_activity(
                    in thread_handle: Handle,
                    in thread_activity: ThreadActivity
                ) -> Result;
                0x33 GetThreadContext3 get_thread_context3(
                    out_ptr out_context: UserPointerMut<ThreadContext>,
                    in thread_handle: Handle
                ) -> Result;
                0x34 WaitForAddress wait_for_address(
                    in address: Address,
                    in arb_type: ArbitrationType,
                    in value: i64,
                    in timeout_ns: i64
                ) -> Result;
                0x35 SignalToAddress signal_to_address(
                    in address: Address,
                    in signal_type: SignalType,
                    in value: i32,
                    in count: i32
                ) -> Result;
                0x36 SynchronizePreemptionState synchronize_preemption_state() -> ();
                0x37 GetResourceLimitPeakValue get_resource_limit_peak_value(
                    out out_peak_value: i64,
                    in resource_limit_handle: Handle,
                    in which: LimitableResource
                ) -> Result;
                0x39 CreateIoPool create_io_pool(
                    out out_handle: Handle,
                    in which: IoPoolType
                ) -> Result;
                0x3A CreateIoRegion create_io_region(
                    out out_handle: Handle,
                    in io_pool: Handle,
                    in physical_address: PhysicalAddress,
                    in size: Size,
                    in mapping: MemoryMapping,
                    in perm: MemoryPermission
                ) -> Result;
                0x3C KernelDebug kernel_debug(
                    in kern_debug_type: KernelDebugType,
                    in arg0: u64,
                    in arg1: u64,
                    in arg2: u64
                ) -> ();
                0x3D ChangeKernelTraceState change_kernel_trace_state(
                    in kern_trace_state: KernelTraceState
                ) -> ();
                0x40 CreateSession create_session(
                    out out_server_session_handle: Handle,
                    out out_client_session_handle: Handle,
                    in is_light: bool,
                    in name: Address
                ) -> Result;
                0x41 AcceptSession accept_session(
                    out out_handle: Handle,
                    in port: Handle
                ) -> Result;
                0x42 ReplyAndReceiveLight reply_and_receive_light(in handle: Handle) -> Result;
                0x43 ReplyAndReceive reply_and_receive(
                    out out_index: i32,
                    in_ptr handles: UserPointer<Handle>,
                    in num_handles: i32,
                    in reply_target: Handle,
                    in timeout_ns: i64
                ) -> Result;
                0x44 ReplyAndReceiveWithUserBuffer reply_and_receive_with_user_buffer(
                    out out_index: i32,
                    in message_buffer: Address,
                    in message_buffer_size: Size,
                    in_ptr handles: UserPointer<Handle>,
                    in num_handles: i32,
                    in reply_target: Handle,
                    in timeout_ns: i64
                ) -> Result;
                0x45 CreateEvent create_event(
                    out out_write_handle: Handle,
                    out out_read_handle: Handle
                ) -> Result;
                0x46 MapIoRegion map_io_region(
                    in io_region: Handle,
                    in address: Address,
                    in size: Size,
                    in perm: MemoryPermission
                ) -> Result;
                0x47 UnmapIoRegion unmap_io_region(
                    in io_region: Handle,
                    in address: Address,
                    in size: Size
                ) -> Result;
                0x48 MapPhysicalMemoryUnsafe map_physical_memory_unsafe(
                    in address: Address,
                    in size: Size
                ) -> Result;
                0x49 UnmapPhysicalMemoryUnsafe unmap_physical_memory_unsafe(
                    in address: Address,
                    in size: Size
                ) -> Result;
                0x4A SetUnsafeLimit set_unsafe_limit(in limit: Size) -> Result;
                0x4B CreateCodeMemory create_code_memory(
                    out out_handle: Handle,
                    in address: Address,
                    in size: Size
                ) -> Result;
                0x4C ControlCodeMemory control_code_memory(
                    in code_memory_handle: Handle,
                    in operation: CodeMemoryOperation,
                    in address: u64,
                    in size: u64,
                    in perm: MemoryPermission
                ) -> Result;
                0x4D SleepSystem sleep_system() -> ();
                0x4E ReadWriteRegister read_write_register(
                    out out_value: u32,
                    in address: PhysicalAddress,
                    in mask: u32,
                    in value: u32
                ) -> Result;
                0x4F SetProcessActivity set_process_activity(
                    in process_handle: Handle,
                    in process_activity: ProcessActivity
                ) -> Result;
                0x50 CreateSharedMemory create_shared_memory(
                    out out_handle: Handle,
                    in size: Size,
                    in owner_perm: MemoryPermission,
                    in remote_perm: MemoryPermission
                ) -> Result;
                0x51 MapTransferMemory map_transfer_memory(
                    in trmem_handle: Handle,
                    in address: Address,
                    in size: Size,
                    in owner_perm: MemoryPermission
                ) -> Result;
                0x52 UnmapTransferMemory unmap_transfer_memory(
                    in trmem_handle: Handle,
                    in address: Address,
                    in size: Size
                ) -> Result;
                0x53 CreateInterruptEvent create_interrupt_event(
                    out out_read_handle: Handle,
                    in interrupt_id: i32,
                    in interrupt_type: InterruptType
                ) -> Result;
                0x54 QueryPhysicalAddress query_physical_address(
                    out out_info: PhysicalMemoryInfo,
                    in address: Address
                ) -> Result;
                0x55 QueryMemoryMapping query_memory_mapping(
                    out out_address: Address,
                    out out_size: Size,
                    in physical_address: PhysicalAddress,
                    in size: Size
                ) -> Result;
                0x56 CreateDeviceAddressSpace create_device_address_space(
                    out out_handle: Handle,
                    in das_address: u64,
                    in das_size: u64
                ) -> Result;
                0x57 AttachDeviceAddressSpace attach_device_address_space(
                    in device_name: DeviceName,
                    in das_handle: Handle
                ) -> Result;
                0x58 DetachDeviceAddressSpace detach_device_address_space(
                    in device_name: DeviceName,
                    in das_handle: Handle
                ) -> Result;
                0x59 MapDeviceAddressSpaceByForce map_device_address_space_by_force(
                    in das_handle: Handle,
                    in process_handle: Handle,
                    in process_address: u64,
                    in size: Size,
                    in device_address: u64,
                    in option: u32
                ) -> Result;
                0x5A MapDeviceAddressSpaceAligned map_device_address_space_aligned(
                    in das_handle: Handle,
                    in process_handle: Handle,
                    in process_address: u64,
                    in size: Size,
                    in device_address: u64,
                    in option: u32
                ) -> Result;
                0x5C UnmapDeviceAddressSpace unmap_device_address_space(
                    in das_handle: Handle,
                    in process_handle: Handle,
                    in process_address: u64,
                    in size: Size,
                    in device_address: u64
                ) -> Result;
                0x5D InvalidateProcessDataCache invalidate_process_data_cache(
                    in process_handle: Handle,
                    in address: u64,
                    in size: u64
                ) -> Result;
                0x5E StoreProcessDataCache store_process_data_cache(
                    in process_handle: Handle,
                    in address: u64,
                    in size: u64
                ) -> Result;
                0x5F FlushProcessDataCache flush_process_data_cache(
                    in process_handle: Handle,
                    in address: u64,
                    in size: u64
                ) -> Result;
                0x60 DebugActiveProcess debug_active_process(
                    out out_handle: Handle,
                    in process_id: u64
                ) -> Result;
                0x61 BreakDebugProcess break_debug_process(in debug_handle: Handle) -> Result;
                0x62 TerminateDebugProcess terminate_debug_process(
                    in debug_handle: Handle
                ) -> Result;
                0x63 GetDebugEvent get_debug_event(
                    out_ptr out_info: UserPointerMut<DebugEventInfo>,
                    in debug_handle: Handle
                ) -> Result;
                0x64 ContinueDebugEvent continue_debug_event(
                    in debug_handle: Handle,
                    in flags: u32,
                    in_ptr thread_ids: UserPointer<u64>,
                    in num_thread_ids: i32
                ) -> Result;
                0x65 GetProcessList get_process_list(
                    out out_num_processes: i32,
                    out_ptr out_process_ids: UserPointerMut<u64>,
                    in max_out_count: i32
                ) -> Result;
                0x66 GetThreadList get_thread_list(
                    out out_num_threads: i32,
                    out_ptr out_thread_ids: UserPointerMut<u64>,
                    in max_out_count: i32,
                    in debug_handle: Handle
                ) -> Result;
                0x67 GetDebugThreadContext get_debug_thread_context(
                    out_ptr out_context: UserPointerMut<ThreadContext>,
                    in debug_handle: Handle,
                    in thread_id: u64,
                    in context_flags: u32
                ) -> Result;
                0x68 SetDebugThreadContext set_debug_thread_context(
                    in debug_handle: Handle,
                    in thread_id: u64,
                    in_ptr context: UserPointer<ThreadContext>,
                    in context_flags: u32
                ) -> Result;
                0x69 QueryDebugProcessMemory query_debug_process_memory(
                    out_ptr out_memory_info: UserPointerMut<MemoryInfo>,
                    out out_page_info: PageInfo,
                    in process_handle: Handle,
                    in address: Address
                ) -> Result;
                0x6A ReadDebugProcessMemory read_debug_process_memory(
                    in buffer: Address,
                    in debug_handle: Handle,
                    in address: Address,
                    in size: Size
                ) -> Result;
                0x6B WriteDebugProcessMemory write_debug_process_memory(
                    in debug_handle: Handle,
                    in buffer: Address,
                    in address: Address,
                    in size: Size
                ) -> Result;
                0x6C SetHardwareBreakPoint set_hardware_break_point(
                    in name: HardwareBreakPointRegisterName,
                    in flags: u64,
                    in value: u64
                ) -> Result;
                0x6D GetDebugThreadParam get_debug_thread_param(
                    out out_64: u64,
                    out out_32: u32,
                    in debug_handle: Handle,
                    in thread_id: u64,
                    in param: DebugThreadParam
                ) -> Result;
                0x6F GetSystemInfo get_system_info(
                    out out: u64,
                    in info_type: SystemInfoType,
                    in handle: Handle,
                    in info_subtype: u64
                ) -> Result;
                0x70 CreatePort create_port(
                    out out_server_handle: Handle,
                    out out_client_handle: Handle,
                    in max_sessions: i32,
                    in is_light: bool,
                    in name: Address
                ) -> Result;
                0x71 ManageNamedPort manage_named_port(
                    out out_server_handle: Handle,
                    in_ptr name: UserPointer<u8>,
                    in max_sessions: i32
                ) -> Result;
                0x72 ConnectToPort connect_to_port(
                    out out_handle: Handle,
                    in port: Handle
                ) -> Result;
                0x73 SetProcessMemoryPermission set_process_memory_permission(
                    in process_handle: Handle,
                    in address: u64,
                    in size: u64,
                    in perm: MemoryPermission
                ) -> Result;
                0x74 MapProcessMemory map_process_memory(
                    in dst_address: Address,
                    in process_handle: Handle,
                    in src_address: u64,
                    in size: Size
                ) -> Result;
                0x75 UnmapProcessMemory unmap_process_memory(
                    in dst_address: Address,
                    in process_handle: Handle,
                    in src_address: u64,
                    in size: Size
                ) -> Result;
                0x76 QueryProcessMemory query_process_memory(
                    out_ptr out_memory_info: UserPointerMut<MemoryInfo>,
                    out out_page_info: PageInfo,
                    in process_handle: Handle,
                    in address: u64
                ) -> Result;
                0x77 MapProcessCodeMemory map_process_code_memory(
                    in process_handle: Handle,
                    in dst_address: u64,
                    in src_address: u64,
                    in size: u64
                ) -> Result;
                0x78 UnmapProcessCodeMemory unmap_process_code_memory(
                    in process_handle: Handle,
                    in dst_address: u64,
                    in src_address: u64,
                    in size: u64
                ) -> Result;
                0x79 CreateProcess create_process(
                    out out_handle: Handle,
                    in_ptr parameters: UserPointer<CreateProcessParameter>,
                    in_ptr caps: UserPointer<u32>,
                    in num_caps: i32
                ) -> Result;
                0x7A StartProcess start_process(
                    in process_handle: Handle,
                    in priority: i32,
                    in core_id: i32,
                    in main_thread_stack_size: u64
                ) -> Result;
                0x7B TerminateProcess terminate_process(in process_handle: Handle) -> Result;
                0x7C GetProcessInfo get_process_info(
                    out out_info: i64,
                    in process_handle: Handle,
                    in info_type: ProcessInfoType
                ) -> Result;
                0x7D CreateResourceLimit create_resource_limit(out out_handle: Handle) -> Result;
                0x7E SetResourceLimitLimitValue set_resource_limit_limit_value(
                    in resource_limit_handle: Handle,
                    in which: LimitableResource,
                    in limit_value: i64
                ) -> Result;
                0x7F CallSecureMonitor call_secure_monitor(out args: SecureMonitorArguments) -> ();
                0x90 MapInsecurePhysicalMemory map_insecure_physical_memory(
                    in address: Address,
                    in size: Size
                ) -> Result;
                0x91 UnmapInsecurePhysicalMemory unmap_insecure_physical_memory(
                    in address: Address,
                    in size: Size
                ) -> Result;
            }
            legacy {
                0x2E LegacyGetFutureThreadInfo legacy_get_future_thread_info(
                    out out_context: LastThreadContext,
                    out out_tls_address: Address,
                    out out_flags: u32,
                    in ns: i64
                ) -> Result;
                0x55 LegacyQueryIoMapping legacy_query_io_mapping(
                    out out_address: Address,
                    in physical_address: PhysicalAddress,
                    in size: Size
                ) -> Result;
                0x64 LegacyContinueDebugEvent legacy_continue_debug_event(
                    in debug_handle: Handle,
                    in flags: u32,
                    in thread_id: u64
                ) -> Result;
            }
        }
    };
}

/// Defines a function `fn(&mut Registers)` for every supervisor call.
///
/// Each function reads the parameters from the registers of the caller, calls
/// the handler with the same name and stores the outputs. A handler gets its
/// parameters in the order of [`for_each_call!`], with `&mut` references for
/// outputs. They start as zero and the caller also gets them if the handler
/// returns an error.
///
/// The arguments are the [`Abi`](crate::abi::Abi) of the caller, the module
/// with its types and the path of the handlers. Use the macro in a module of
/// its own.
///
/// ```ignore
/// mod calls_64 {
///     ams_svc::call_wrappers!(AARCH64, lp64, crate::handlers_64);
/// }
/// mod calls_32 {
///     ams_svc::call_wrappers!(AARCH32, ilp32, crate::handlers_32);
/// }
/// ```
#[macro_export]
#[doc(alias = "KernelSvcWrapper")]
macro_rules! call_wrappers {
    ($abi:ident, $types:ident, $($handlers:tt)+) => {
        #[allow(unused_imports)]
        use $crate::{aarch64::ThreadContext, $types::*, *};

        $crate::for_each_call!([$crate::__call_wrappers] $abi [$($handlers)+]);
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __call_wrappers {
    (
        [$abi:ident $handlers:tt]
        calls { $($call:tt)* }
        legacy { $($legacy:tt)* }
    ) => {
        $crate::__call_wrappers!(@each $abi $handlers $($call)* $($legacy)*);
    };
    (@each $abi:ident $handlers:tt $(
        $id:literal $name:ident $function:ident(
            $($direction:ident $parameter:ident: $type:ty),*
        ) -> $result:ty;
    )*) => {$(
        $crate::__call_wrappers!(
            @one $abi $handlers $name $function($($direction $parameter: $type),*) -> $result
        );
    )*};
    (@one $abi:ident [$($handlers:tt)+] $name:ident $function:ident(
        $($direction:ident $parameter:ident: $type:ty),*
    ) -> $result:ty) => {
        #[doc = concat!("Runs `", stringify!($name), "` with the registers of the caller.")]
        #[allow(unused_assignments, unused_mut, unused_variables)]
        pub fn $function(registers: &mut $crate::abi::Registers) {
            const LAYOUT: $crate::abi::Layout = $crate::abi::Layout::new::<$result>(
                $crate::abi::Abi::$abi,
                &[$($crate::abi::Parameter::new::<$type>(
                    $crate::__call_wrappers!(@direction $direction)
                )),*],
            );
            let mut call = $crate::abi::Call::new(&LAYOUT, registers);
            let mut index = 0;
            $(
                let mut $parameter: $type =
                    $crate::__call_wrappers!(@load $direction call index);
                index += 1;
            )*
            let result = $($handlers)+::$function(
                $($crate::__call_wrappers!(@pass $direction $parameter)),*
            );
            call.set_result::<$result>(result);
            let mut index = 0;
            $(
                $crate::__call_wrappers!(@store $direction call index $parameter);
                index += 1;
            )*
            *registers = call.finish();
        }
    };

    (@direction in) => { $crate::abi::Direction::In };
    (@direction out) => { $crate::abi::Direction::Out };
    (@direction in_ptr) => { $crate::abi::Direction::InPointer };
    (@direction out_ptr) => { $crate::abi::Direction::OutPointer };

    (@load out $call:ident $index:ident) => { Default::default() };
    (@load $direction:ident $call:ident $index:ident) => { $call.input($index) };

    (@pass out $parameter:ident) => { &mut $parameter };
    (@pass $direction:ident $parameter:ident) => { $parameter };

    (@store out $call:ident $index:ident $parameter:ident) => {
        $call.set_output($index, $parameter)
    };
    (@store $direction:ident $call:ident $index:ident $parameter:ident) => {};
}

macro_rules! define_ids {
    (
        []
        calls { $($id:literal $name:ident $function:ident($($parameters:tt)*) -> $result:ty;)* }
        legacy { $(
            $legacy_id:literal $legacy:ident $legacy_function:ident($($legacy_parameters:tt)*)
                -> $legacy_result:ty;
        )* }
    ) => {
        /// The number of a supervisor call.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(u32)]
        pub enum SvcId { $($name = $id),* }

        impl SvcId {
            pub const fn from_raw(id: u32) -> Option<Self> {
                match id {
                    $($id => Some(Self::$name),)*
                    _ => None,
                }
            }

            /// Returns the name from before the interface changed.
            pub const fn legacy_name(self) -> Option<&'static str> {
                match self as u32 {
                    $($legacy_id => Some(stringify!($legacy)),)*
                    _ => None,
                }
            }
        }
    };
}

for_each_call!([define_ids]);
