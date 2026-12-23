// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::{FatalErrorContext, SUPPORTED_HOS_VERSION, TargetFirmware, Version};

#[test]
fn target_firmware_encoding() {
    assert_eq!(TargetFirmware::V1_0_0.raw(), 0x0100_0000);
    assert_eq!(TargetFirmware::V20_1_5.raw(), 0x1401_0500);
    assert_eq!(TargetFirmware::with_revision(1, 2, 3, 4).raw(), 0x0102_0304);
    assert_eq!(TargetFirmware::from_raw(0x0102_0304).revision(), 4);
    assert_eq!(TargetFirmware::V13_2_1.version(), Version::new(13, 2, 1));
}

#[test]
fn target_firmwares_are_ordered() {
    assert!(TargetFirmware::ALL.is_sorted_by(|a, b| a < b));
    assert_eq!(TargetFirmware::ALL.last(), Some(&TargetFirmware::MAX));
    assert!(TargetFirmware::V9_2_0 < TargetFirmware::V10_0_0);
    assert!(TargetFirmware::MIN < TargetFirmware::V1_0_0);
    assert_eq!(
        TargetFirmware::from(SUPPORTED_HOS_VERSION),
        TargetFirmware::CURRENT
    );
}

#[test]
fn firmware_formatting() {
    assert_eq!(TargetFirmware::V10_0_4.to_string(), "10.0.4");
}

#[test]
fn fatal_error_context_bytes() {
    let mut context: FatalErrorContext = bytemuck::Zeroable::zeroed();
    assert!(!context.is_valid());
    context.magic = FatalErrorContext::MAGIC;
    context.sp = 0x1122_3344_5566_7788;
    let bytes = bytemuck::bytes_of(&context);
    assert_eq!(bytes.len(), 0x450);
    assert_eq!(&bytes[..4], b"AFE2");
    assert_eq!(bytes[0x108..0x110], 0x1122_3344_5566_7788u64.to_le_bytes());

    let copy: FatalErrorContext = bytemuck::pod_read_unaligned(bytes);
    assert!(copy.is_valid());
    assert_eq!(copy.sp, context.sp);
}
