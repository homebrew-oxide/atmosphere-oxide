// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::sync::atomic::AtomicU32;

use ams_results::{Error, svc};
use ams_svc::ipc::{
    MapAliasAttribute, MapAliasDescriptor, MessageBuffer, MessageCounts, MessageHeader,
    MessageLayout, PointerDescriptor, ReceiveListCountType, ReceiveListEntry, SpecialHeader,
};
use ams_svc::{
    BreakPointType, BreakReason, CreateProcessParameter, CreateProcessParameterFlag, DebugEvent,
    DebugException, DebugInfo, Handle, KernelVersion, MapDeviceAddressSpaceFlag,
    MapDeviceAddressSpaceOption, MemoryInfo, MemoryPermission, MemoryState, SpecificException,
    ThreadExitReason, Tick, aarch32, aarch64, ilp32, lp64,
};
use ams_util::TimeSpan;
use bytemuck::{Pod, Zeroable};

fn buffer<const N: usize>(words: [u32; N]) -> [AtomicU32; N] {
    words.map(AtomicU32::new)
}

fn words(buffer: &[AtomicU32]) -> Vec<u32> {
    let mut words = vec![0; buffer.len()];
    MessageBuffer::new(buffer).read(0, &mut words);
    words
}

#[test]
fn message() {
    let counts = MessageCounts {
        pointers: 1,
        sends: 1,
        receives: 1,
        exchanges: 0,
        raw: 8,
        receive_list: ReceiveListCountType(3),
    };
    let header = MessageHeader::new(4, true, counts);
    let special = SpecialHeader::new(true, 1, 2);
    let storage = buffer([0; 32]);
    let message = MessageBuffer::new(&storage);

    assert_eq!(message.set_header(header), 2);
    assert_eq!(message.set_special_header(special), 3);
    assert_eq!(
        words(&storage)[..3],
        [0x0111_0004, 0x8000_0C08, 0b0_0010_0001_1]
    );
    assert_eq!(message.header(), header);
    assert_eq!(message.special_header(header), special);
    assert_eq!(header.map_alias_count(), 2);

    let layout = MessageLayout::new(header, special);
    assert_eq!(layout.special_data(), 3);
    assert_eq!(layout.pointer_descriptors(), 3 + 2 + 3);
    assert_eq!(layout.map_alias_descriptors(), 8 + 2);
    assert_eq!(layout.raw_data(), 10 + 6);
    assert_eq!(layout.receive_list(), 16 + 8);
    assert_eq!(layout.words(), 24 + 2);

    let index = message.set_u64(3, 0x51);
    let index = message.set_handle(index, Handle(0x1234));
    assert_eq!(index, 6);
    assert_eq!(message.get_u64(3), 0x51);
    assert_eq!(message.handle(5), Handle(0x1234));
}

#[test]
fn empty_message() {
    let header = MessageHeader::default();
    let layout = MessageLayout::new(header, SpecialHeader::NONE);
    assert_eq!(layout.words(), 2);
    let single = header.with_receive_list_count(ReceiveListCountType::TO_SINGLE_BUFFER);
    assert_eq!(MessageLayout::new(single, SpecialHeader::NONE).words(), 4);
    let to_message = header.with_receive_list_count(ReceiveListCountType::TO_MESSAGE_BUFFER);
    assert_eq!(
        MessageLayout::new(to_message, SpecialHeader::NONE).words(),
        2
    );
}

#[test]
fn receive_list_with_an_offset() {
    let storage = buffer([0, 0x0400 | 0x30 << 20]);
    let header = MessageBuffer::new(&storage).header();
    let layout = MessageLayout::new(header, SpecialHeader::NONE);
    assert_eq!(layout.receive_list(), 0x30);
}

#[test]
fn descriptors() {
    let storage = buffer([0; 8]);
    let message = MessageBuffer::new(&storage);
    let address = 0x5A_8765_4321;

    let alias = MapAliasDescriptor::new(address, 0xC_0000_1000, MapAliasAttribute::NON_DEVICE_IPC);
    assert_eq!(message.set(0, alias), 3);
    assert_eq!(words(&storage)[..3], [0x1000, 0x8765_4321, 0xAC00_0017]);
    let read: MapAliasDescriptor = message.get(0);
    assert_eq!(read, alias);
    assert_eq!((read.address(), read.size()), (address, 0xC_0000_1000));
    assert_eq!(read.attribute(), MapAliasAttribute::NON_DEVICE_IPC);

    let pointer = PointerDescriptor::new(address, 0x1234, 5);
    assert_eq!(message.set(1, pointer), 3);
    assert_eq!(words(&storage)[1..3], [0x1234_A145, 0x8765_4321]);
    let read: PointerDescriptor = message.get(1);
    assert_eq!(
        (read.address(), read.size(), read.index()),
        (address, 0x1234, 5)
    );

    let entry = ReceiveListEntry::new(address, 0x500);
    assert_eq!(message.set(2, entry), 4);
    assert_eq!(words(&storage)[2..4], [0x8765_4321, 0x0500_005A]);
    let read: ReceiveListEntry = message.get(2);
    assert_eq!((read.address(), read.size()), (address, 0x500));
}

#[test]
fn async_result() {
    let storage = buffer([0; 3]);
    let message = MessageBuffer::new(&storage);
    assert_eq!(message.async_result(), Ok(()));
    let error: Error = svc::TIMED_OUT;
    message.set_async_result(Err(error));
    assert_eq!(words(&storage), [0, 0, error.raw()]);
    assert_eq!(message.async_result(), Err(error));
    message.set_u32(0, 1);
    assert_eq!(message.async_result(), Ok(()));
}

#[test]
fn debug_events() {
    let events = [
        DebugInfo::CreateProcess {
            program_id: 0x0100_0000_0000_1000,
            process_id: 0x51,
            name: *b"application\0",
            flags: 0x27,
            user_exception_context_address: 0x7000,
        },
        DebugInfo::CreateThread {
            thread_id: 5,
            tls_address: 0x8000,
        },
        DebugInfo::ExitThread {
            reason: ThreadExitReason::EXIT_PROCESS,
        },
    ];
    let exceptions = [
        SpecificException::UndefinedInstruction {
            instruction: 0xD4200000,
        },
        SpecificException::DataAbort { address: 0x10 },
        SpecificException::AlignmentFault { address: 0x11 },
        SpecificException::BreakPoint {
            kind: BreakPointType::HARDWARE_DATA,
            address: 0x20,
        },
        SpecificException::UserBreak {
            reason: BreakReason::ASSERT,
            address: 0x30,
            size: 0x40,
        },
        SpecificException::DebuggerBreak {
            active_thread_ids: [1, 2, 3, u64::MAX],
        },
        SpecificException::UndefinedSystemCall { id: 0x7F },
        SpecificException::Other {
            kind: DebugException::DEBUGGER_ATTACHED,
            raw: 0x99,
        },
    ]
    .map(|specific| DebugInfo::Exception {
        address: 0x9000,
        specific,
    });

    for info in events.into_iter().chain(exceptions) {
        let event = lp64::DebugEventInfo::new(1, 2, info);
        assert_eq!((event.kind, event.info()), (info.kind(), Some(info)));
        let event = ilp32::DebugEventInfo::new(1, 2, info);
        assert_eq!((event.kind, event.info()), (info.kind(), Some(info)));
    }

    let mut unknown = lp64::DebugEventInfo::new(0, 0, events[1]);
    unknown.kind = DebugEvent(77);
    assert_eq!(unknown.info(), None);
}

#[test]
fn version() {
    assert_eq!(KernelVersion::REQUIRED.bits(), 0x30);
    let supported = KernelVersion::SUPPORTED;
    assert_eq!((supported.major(), supported.minor()), (27, 2));
    assert_eq!((supported.sdk_major(), supported.sdk_minor()), (23, 2));
}

#[test]
fn flags_and_names() {
    let flags = CreateProcessParameterFlag::from_bits_retain(0x127);
    assert_eq!(
        flags.address_space(),
        CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39
    );
    assert_eq!(
        flags.pool_partition(),
        CreateProcessParameterFlag::POOL_PARTITION_SYSTEM
    );
    assert_eq!(CreateProcessParameterFlag::all().bits(), 0x23FFF);
    assert_eq!(
        format!("{:?} {:?}", MemoryState::CODE_OUT, MemoryState(0x18)),
        "CODE_OUT MemoryState(0x18)"
    );

    let option = MapDeviceAddressSpaceOption::encode(
        MemoryPermission::READ_WRITE,
        MapDeviceAddressSpaceFlag::NOT_IO_REGISTER,
    );
    assert_eq!(option.bits(), 0x1_0003);
    assert_eq!(option.permission(), MemoryPermission::READ_WRITE);
}

#[test]
fn tick() {
    assert_eq!(Tick::from(TimeSpan::from_secs(2)), Tick(38_400_000));
    assert_eq!(Tick::from(TimeSpan::from_nanos(1)), Tick(1));
    assert_eq!(Tick(5) + TimeSpan::from_millis(1) - Tick(4), Tick(19_201));
}

/// A kernel copies these from and to the memory of a process.
#[test]
fn types_in_process_memory_are_plain_bytes() {
    fn is_pod<T: Pod>() {}
    is_pod::<Handle>();
    is_pod::<MemoryInfo>();
    is_pod::<aarch64::ThreadContext>();
    is_pod::<aarch64::ExceptionInfo>();
    is_pod::<aarch64::ProcessLocalRegion>();
    is_pod::<aarch32::ExceptionInfo>();
    is_pod::<aarch32::ProcessLocalRegion>();
    is_pod::<lp64::LastThreadContext>();
    is_pod::<lp64::PhysicalMemoryInfo>();
    is_pod::<lp64::SecureMonitorArguments>();
    is_pod::<lp64::DebugEventInfo>();
    is_pod::<ilp32::LastThreadContext>();
    is_pod::<ilp32::PhysicalMemoryInfo>();
    is_pod::<ilp32::SecureMonitorArguments>();
    is_pod::<ilp32::DebugEventInfo>();

    // Values that have no name stay as they are.
    let mut parameter = CreateProcessParameter::zeroed();
    bytemuck::bytes_of_mut(&mut parameter).fill(0xFF);
    assert_eq!(parameter.flags.bits(), u32::MAX);
    assert_eq!(parameter.resource_limit, Handle(u32::MAX));
    assert_eq!(bytemuck::bytes_of(&parameter), [0xFF; 0x30]);
}
