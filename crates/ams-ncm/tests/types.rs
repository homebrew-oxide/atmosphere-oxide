// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fs::ContentAttributes;
use ams_ncm::{ContentInfo, ContentMetaAttributes, ContentMetaInfo, Path, RightsId};
use ams_ncm_types::{ContentId, ContentMetaKey, ContentMetaType, ContentType};
use ams_results::fs;

#[test]
fn paths_end_with_a_zero() {
    let path = Path::new(&[b'a'; 0x2FF]).unwrap();
    assert_eq!(path.as_bytes().len(), 0x2FF);
    assert!(path.is_valid() && !path.is_empty());
    assert_eq!(Path::new(&[b'a'; 0x300]), Err(fs::TOO_LONG_PATH));

    let path = Path::format(format_args!("{}:/{:02x}", "@System", 10)).unwrap();
    assert_eq!(path, Path::from_static("@System:/0a"));
    assert_eq!(
        Path::format(format_args!("{:0800}", 1)),
        Err(fs::TOO_LONG_PATH)
    );
}

#[test]
fn paths_of_clients_can_have_no_zero() {
    let path: Path = bytemuck::cast([b'a'; 0x300]);
    assert!(!path.is_valid());
    assert_eq!(path.as_bytes().len(), 0x2FF);
}

#[test]
fn content_info_layout() {
    let id = ContentId(*b"0123456789abcdef");
    let attributes = ContentAttributes::from_bits_retain(0xF2);
    let info = ContentInfo::new(id, 0x12_3456_789A, attributes, ContentType::CONTROL, 7);
    let bytes = [
        &b"0123456789abcdef"[..],
        &[0x9A, 0x78, 0x56, 0x34, 0x12, 0xF2, 3, 7],
    ]
    .concat();
    assert_eq!(bytemuck::bytes_of(&info), bytes);
    assert_eq!(info.size(), 0x12_3456_789A);
    assert_eq!(info.attributes().bits(), 2);
}

#[test]
fn other_layouts() {
    let attributes = ContentMetaAttributes::REBOOTLESS;
    let info = ContentMetaInfo::new(1, 2, ContentMetaType::SYSTEM_DATA, attributes);
    let bytes = [1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 2, 2, 0, 0];
    assert_eq!(bytemuck::bytes_of(&info), bytes);
    let key = ContentMetaKey::new(1, 2, ContentMetaType::SYSTEM_DATA);
    assert_eq!(info.key(), key);

    let rights_id = RightsId::new(ams_fs::RightsId([5; 16]), 9);
    assert_eq!(bytemuck::bytes_of(&rights_id)[15..18], [5, 9, 0]);
}
