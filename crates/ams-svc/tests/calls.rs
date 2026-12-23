// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs calls with handlers that write down what they get.

#![allow(dead_code)]

use std::cell::RefCell;

use ams_svc::SvcId;
use ams_svc::abi::{Registers, Value};

thread_local! {
    static ARGUMENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// An output with a different number in each of its words.
fn sample<T: Value>() -> T {
    T::from_words(&std::array::from_fn(|i| 0xA0 + i as u32))
}

macro_rules! handler_type {
    (out $type:ty) => {
        &mut $type
    };
    ($direction:ident $type:ty) => {
        $type
    };
}

macro_rules! handle {
    (out $parameter:ident) => {
        *$parameter = sample()
    };
    ($direction:ident $parameter:ident) => {
        ARGUMENTS.with_borrow_mut(|arguments| arguments.push(format!("{:?}", $parameter)))
    };
}

macro_rules! handlers {
    ([] calls { $($call:tt)* } legacy { $($legacy:tt)* }) => {
        handlers!(@each $($call)* $($legacy)*);
    };
    (@each $(
        $id:literal $name:ident $function:ident(
            $($direction:ident $parameter:ident: $type:ty),*
        ) -> $result:ty;
    )*) => {$(
        #[allow(clippy::too_many_arguments, clippy::unused_unit)]
        pub fn $function($($parameter: handler_type!($direction $type)),*) -> $result {
            ARGUMENTS.with_borrow_mut(Vec::clear);
            $(handle!($direction $parameter);)*
            <$result>::from_words(&[0x1234; 16])
        }
    )*};
}

mod handlers_64 {
    use super::*;
    use ams_svc::{aarch64::ThreadContext, lp64::*, *};
    ams_svc::for_each_call!([handlers]);
}

mod handlers_32 {
    use super::*;
    use ams_svc::{aarch64::ThreadContext, ilp32::*, *};
    ams_svc::for_each_call!([handlers]);
}

mod calls_64 {
    ams_svc::call_wrappers!(AARCH64, lp64, crate::handlers_64);
}

mod calls_32 {
    ams_svc::call_wrappers!(AARCH32, ilp32, crate::handlers_32);
}

/// Returns the inputs that the handler gets and the registers after the call.
/// Before it, each register holds its own number.
fn run(call: fn(&mut Registers)) -> (Vec<String>, Registers) {
    let mut registers = [0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17];
    call(&mut registers);
    (ARGUMENTS.take(), registers)
}

#[test]
fn simple_call() {
    let expected = vec!["Size(0x11)".to_owned()];
    assert_eq!(
        run(calls_64::set_heap_size),
        (expected.clone(), [0x1234, 0xA1_0000_00A0, 0, 0, 0, 0, 0, 0])
    );
    // A 32-bit call keeps the registers after the first four.
    assert_eq!(
        run(calls_32::set_heap_size),
        (expected, [0x1234, 0xA0, 0, 0, 0x14, 0x15, 0x16, 0x17])
    );
}

#[test]
fn parameters_on_the_stack() {
    let (arguments, registers) = run(calls_64::create_thread);
    let expected = [
        "Address(0x11)",
        "Address(0x12)",
        "Address(0x13)",
        "20",
        "21",
    ];
    assert_eq!(arguments, expected);
    assert_eq!(registers, [0x1234, 0xA0, 0, 0, 0, 0, 0, 0]);

    // The priority and the core are on the stack in the C ABI.
    let (arguments, registers) = run(calls_32::create_thread);
    let expected = [
        "Address(0x11)",
        "Address(0x12)",
        "Address(0x13)",
        "16",
        "20",
    ];
    assert_eq!(arguments, expected);
    assert_eq!(registers, [0x1234, 0xA0, 0, 0, 0, 0x15, 0x16, 0x17]);
}

#[test]
fn register_pairs() {
    // The mask starts at an even register.
    let (arguments, _) = run(calls_32::set_thread_core_mask);
    let mask = 0x13_0000_0012u64;
    assert_eq!(arguments, ["Handle(0x10)", "17", &mask.to_string()]);

    // The subtype does not fit after the handle and gets the free registers.
    let (arguments, registers) = run(calls_32::get_info);
    let subtype = 0x13_0000_0010u64;
    let expected = [
        "SYSTEM_RESOURCE_SIZE_USED",
        "Handle(0x12)",
        &subtype.to_string(),
    ];
    assert_eq!(arguments, expected);
    assert_eq!(registers, [0x1234, 0xA0, 0xA1, 0, 0x14, 0x15, 0x16, 0x17]);
}

#[test]
fn many_parameters() {
    let (arguments, registers) = run(calls_32::map_device_address_space_by_force);
    let (process_address, device_address) = (0x13_0000_0012u64, 0x16_0000_0015u64);
    assert_eq!(
        arguments,
        [
            "Handle(0x10)",
            "Handle(0x11)",
            &process_address.to_string(),
            "Size(0x14)",
            &device_address.to_string(),
            "23"
        ]
    );
    assert_eq!(registers, [0x1234, 0, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn large_outputs() {
    let (_, registers) = run(calls_64::query_physical_address);
    let expected = [
        0x1234,
        0xA1_0000_00A0,
        0xA3_0000_00A2,
        0xA5_0000_00A4,
        0,
        0,
        0,
        0,
    ];
    assert_eq!(registers, expected);

    let (_, registers) = run(calls_32::query_physical_address);
    assert_eq!(
        registers,
        [0x1234, 0xA0, 0xA1, 0xA2, 0xA3, 0x15, 0x16, 0x17]
    );

    let (_, registers) = run(calls_32::get_last_thread_info);
    assert_eq!(
        registers,
        [0x1234, 0xA0, 0xA1, 0xA2, 0xA3, 0xA0, 0xA0, 0x17]
    );

    // No result, so the output starts at the first register.
    let (_, registers) = run(calls_32::call_secure_monitor);
    assert_eq!(registers, [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7]);
}

#[test]
fn pointers_and_booleans() {
    let (arguments, registers) = run(calls_64::query_memory);
    assert_eq!(arguments, ["UserPointerMut(0x10)", "Address(0x12)"]);
    assert_eq!(registers, [0x1234, 0xA0, 0, 0, 0, 0, 0, 0]);

    let (arguments, _) = run(calls_64::create_session);
    assert_eq!(arguments, ["false", "Address(0x13)"]);
    let (arguments, _) = run(calls_64::create_port);
    assert_eq!(arguments, ["18", "true", "Address(0x14)"]);
}

#[test]
fn calls_without_a_result() {
    let (arguments, registers) = run(calls_64::exit_process);
    assert!(arguments.is_empty());
    assert_eq!(registers, [0; 8]);
    let (_, registers) = run(calls_32::get_system_tick);
    assert_eq!(registers, [0x1234, 0x1234, 0, 0, 0x14, 0x15, 0x16, 0x17]);
}

#[test]
fn numbers() {
    assert_eq!(SvcId::SetHeapSize as u32, 0x01);
    assert_eq!(
        SvcId::from_raw(0x91),
        Some(SvcId::UnmapInsecurePhysicalMemory)
    );
    assert_eq!(SvcId::from_raw(0x5B), None);
    assert_eq!(
        SvcId::QueryMemoryMapping.legacy_name(),
        Some("LegacyQueryIoMapping")
    );
}
