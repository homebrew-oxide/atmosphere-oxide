// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fssrv_sf::Path;
use ams_results::fs::{INVALID_CHARACTER, TOO_LONG_PATH};

#[test]
fn separators() {
    for (path, expected) in [
        (r"/a\b", r"/a/b"),
        (r"mount:/a\b", r"mount:/a/b"),
        (r"mount:\a", r"mount:/a"),
        (r"//server/share\a", r"\\server/share\a"),
        (r"@Host://server/a", r"@Host:\\server/a"),
        (r"mount://server/a", r"mount://server/a"),
        (r"C:\a", r"C:\a"),
        (r"\\server\share", r"\\server\share"),
        ("", ""),
    ] {
        let converted = Path::convert(path.as_bytes()).unwrap();
        assert_eq!(converted.as_bytes(), expected.as_bytes(), "{path}");
        assert_eq!(Path::format(format_args!("{path}")), Ok(converted));
    }
    assert_eq!(Path::convert(b"mo*nt:/a"), Err(INVALID_CHARACTER));
}

#[test]
fn length() {
    let longest = [b'a'; 0x300];
    assert_eq!(Path::new(&longest).unwrap().as_bytes(), longest);
    assert_eq!(Path::new(&[b'a'; 0x301]), Err(TOO_LONG_PATH));
    assert_eq!(Path::convert(&[b'a'; 0x301]), Err(TOO_LONG_PATH));

    let text = "a".repeat(0x300);
    let path = Path::format(format_args!("{text}")).unwrap();
    assert_eq!(path.as_bytes(), longest);
    assert_eq!(Path::format(format_args!("{text}b")), Err(TOO_LONG_PATH));
}

#[test]
fn a_path_without_a_zero_byte_ends() {
    let path: Path = bytemuck::cast([b'a'; 0x301]);
    assert_eq!(path.as_bytes().len(), 0x300);
}
