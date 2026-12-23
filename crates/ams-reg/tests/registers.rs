// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::cell::UnsafeCell;

use ams_reg::{Field, FieldSet, FieldType, Mmio, Register, Registers, fields, registers, values};

registers! {
    pub block Device: 0x20;
    CONTROL = 0x00;
    STATUS = 0x04;
    BYTE: u8 = 0x09;
    HALF: u16 = 0x0A;
    WIDE: u64 = 0x10;
}

fields! {
    Device:
    CONTROL_ENABLE: bool = 0;
    CONTROL_MODE: Mode = 4;
    CONTROL_COUNT = 8, 8;
    CONTROL_TOP = 28, 4;
    WHOLE = 0, 32;
}

values! {
    pub enum Mode { Off, Slow, Fast, Reserved3 }
}

#[repr(align(8))]
struct Memory(UnsafeCell<[u32; 8]>);

fn with_device(test: impl FnOnce(Mmio<Device>)) {
    let memory = Memory(UnsafeCell::new([0; 8]));
    // SAFETY: The memory lives until the end of the function, is aligned and
    // as large as the block, and only the device accesses it.
    test(unsafe { Mmio::new(memory.0.get().expose_provenance()) });
}

#[test]
fn masks_and_values() {
    assert_eq!(CONTROL_ENABLE.mask(), 1);
    assert_eq!(CONTROL_MODE.mask(), 0x30);
    assert_eq!(CONTROL_TOP.mask(), 0xF000_0000);
    assert_eq!(WHOLE.mask(), u32::MAX);
    assert_eq!(CONTROL_MODE.width(), Mode::WIDTH);

    let set = CONTROL_MODE.value(Mode::Fast) | CONTROL_COUNT.value(0x1FF);
    assert_eq!((set.mask(), set.bits()), (0xFF30, 0xFF20));
    assert_eq!(set.apply_to(0xAAAA_5555u32), 0xAAAA_FF65);
    assert!(set.matches(0xFFFF_FF2Fu32));
    assert!(!set.matches(0xFFFF_FF3Fu32));

    const CONSTANT: FieldSet<Device> = CONTROL_COUNT.raw_value(2).or(CONTROL_TOP.raw_value(1));
    assert_eq!(CONSTANT.bits(), 0x1000_0200);
}

#[test]
fn fields_in_values() {
    let mut value = 0xFFFF_FFFF_0000_0000u64;
    CONTROL_COUNT.set(&mut value, 0x12);
    assert_eq!(value, 0xFFFF_FFFF_0000_1200);
    assert_eq!(CONTROL_COUNT.get(value), 0x12);
    assert_eq!(CONTROL_MODE.get(0x30u8), Mode::Reserved3);
    assert!(CONTROL_ENABLE.get(1u16));
}

#[test]
fn accesses() {
    with_device(|device| {
        device.write(CONTROL, 0xFFFF_FFFF);
        device.modify(CONTROL, CONTROL_MODE.value(Mode::Slow));
        assert_eq!(device.read(CONTROL), 0xFFFF_FFDF);
        assert_eq!(device.get(CONTROL, CONTROL_MODE), Mode::Slow);
        assert!(device.has(CONTROL, CONTROL_MODE.value(Mode::Slow)));

        device.write_fields(CONTROL, CONTROL_COUNT.value(1) | CONTROL_ENABLE.value(true));
        assert_eq!(device.read(CONTROL), 0x101);
        device.set_bits(CONTROL, CONTROL_TOP.mask());
        assert_eq!(device.read(CONTROL), 0xF000_0101);
        device.clear_bits(CONTROL, 1);
        assert_eq!(device.read(CONTROL), 0xF000_0100);
        device.mask_bits(CONTROL, CONTROL_TOP.mask());
        assert_eq!(device.read(CONTROL), 0xF000_0000);
        assert_eq!(device.read(STATUS), 0);
    });
}

#[test]
fn other_widths() {
    with_device(|device| {
        device.write(BYTE, 0x12);
        device.write(HALF, 0x5634);
        assert_eq!(device.read(Register::<Device>::new(8)), 0x5634_1200);

        device.write(WIDE, 0x0123_4567_89AB_CDEF);
        device.clear_bits(WIDE, 0xFF);
        assert_eq!(device.read(WIDE), 0x0123_4567_89AB_CD00);
        // The mask has 32 bits and fields only cover the low half.
        device.modify(WIDE, CONTROL_COUNT.value(0));
        assert_eq!(device.read(WIDE), 0x0123_4567_89AB_0000);
        assert_eq!(device.read(CONTROL.add(0x14)), 0x0123_4567);
    });
}

#[test]
#[should_panic = "outside"]
fn register_must_be_in_block() {
    let _ = Register::<Device, u64>::new(0x1C);
}

#[test]
#[should_panic = "aligned"]
fn register_must_be_aligned() {
    let _ = Register::<Device, u32>::new(2);
}

#[test]
#[should_panic = "width"]
fn field_must_fit_its_type() {
    let _ = Field::<Device, Mode>::new(0, 3);
}
