// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

// The tables have the values of the tests in upstream's `source/fs/tests`.

use std::string::ToString;
use std::vec::Vec;

use ams_results::fs::{
    DIRECTORY_UNOBTAINABLE, INVALID_CHARACTER, INVALID_PATH_FORMAT, NOT_IMPLEMENTED,
    NOT_NORMALIZED, TOO_LONG_PATH,
};

use super::normalizer::{self, Options, Output};
use super::text::until_nul;
use super::*;

const DEFAULT_BUFFER_SIZE: usize = ENTRY_NAME_LENGTH_MAX + 1;

const SUB_PATHS: &[(&str, &str, bool)] = &[
    ("//a/b", "/a", false),
    ("/a", "//a/b", false),
    ("//a/b", "\\\\a", false),
    ("//a/b", "//a", true),
    ("/", "/a", true),
    ("/a", "/", true),
    ("/", "/", false),
    ("", "", false),
    ("/", "", true),
    ("/", "mount:/a", false),
    ("mount:/", "mount:/", false),
    ("mount:/a/b", "mount:/a/b", false),
    ("mount:/a/b", "mount:/a/b/c", true),
    ("/a/b", "/a/b/c", true),
    ("/a/b/c", "/a/b", true),
    ("/a/b", "/a/b", false),
    ("/a/b", "/a/b\\c", false),
];

#[test]
fn sub_paths() {
    for &(a, b, expected) in SUB_PATHS {
        assert_eq!(
            is_sub_path(a.as_bytes(), b.as_bytes()),
            expected,
            "{a:?} {b:?}"
        );
    }
}

/// Checks a result and what the buffer has before the zero byte.
fn check(
    path: &str,
    (result, buffer): (Result, &[u8]),
    (expected, normalized): (Result, &str),
) -> usize {
    assert_eq!(result, expected, "{path:?}");
    let written = until_nul(buffer);
    if expected.is_ok() {
        assert_eq!(written, normalized.as_bytes(), "{path:?}");
    } else {
        // Upstream allows more text than expected after an error.
        assert!(
            written.starts_with(normalized.as_bytes()),
            "{path:?} {written:?}"
        );
    }
    written.len()
}

fn normalize_component(path: &str, size: usize, options: Options) -> (Result, Vec<u8>) {
    let mut buffer = std::vec![0xCC; size];
    let mut out = Output::new(&mut buffer);
    let result = normalizer::normalize(&mut out, path.as_bytes(), options);
    if matches!(result, Ok(()) | Err(TOO_LONG_PATH)) {
        out.terminate();
    }
    (result, buffer)
}

/// Path, flags for Windows, relative paths and all characters, normalized path, length, result.
type Normalized = (&'static str, bool, bool, bool, &'static str, usize, Result);

const NORMALIZED: &[Normalized] = &[
    ("/aa/bb/c/", false, true, false, "/aa/bb/c", 8, Ok(())),
    (
        "aa/bb/c/",
        false,
        false,
        false,
        "",
        0,
        Err(INVALID_PATH_FORMAT),
    ),
    ("aa/bb/c/", false, true, false, "/aa/bb/c", 8, Ok(())),
    (
        "mount:a/b",
        false,
        true,
        false,
        "/",
        0,
        Err(INVALID_CHARACTER),
    ),
    ("mo|unt:a/b", false, true, true, "/mo|unt:a/b", 11, Ok(())),
    ("/aa/bb/../..", true, false, false, "/", 1, Ok(())),
    ("/aa/bb/../../..", true, false, false, "/", 1, Ok(())),
    (
        "/aa/bb/../../..",
        false,
        false,
        false,
        "/aa/bb/",
        0,
        Err(DIRECTORY_UNOBTAINABLE),
    ),
    ("aa/bb/../../..", true, true, false, "/", 1, Ok(())),
    (
        "aa/bb/../../..",
        false,
        true,
        false,
        "/aa/bb/",
        0,
        Err(DIRECTORY_UNOBTAINABLE),
    ),
    ("mount:a/b", false, true, true, "/mount:a/b", 10, Ok(())),
    ("/a|/bb/cc", false, false, true, "/a|/bb/cc", 9, Ok(())),
    ("/>a/bb/cc", false, false, true, "/>a/bb/cc", 9, Ok(())),
    ("/aa/.</cc", false, false, true, "/aa/.</cc", 9, Ok(())),
    ("/aa/..</cc", false, false, true, "/aa/..</cc", 10, Ok(())),
    ("", false, false, false, "", 0, Err(INVALID_PATH_FORMAT)),
    ("/", false, false, false, "/", 1, Ok(())),
    ("/.", false, false, false, "/", 1, Ok(())),
    ("/./", false, false, false, "/", 1, Ok(())),
    (
        "/..",
        false,
        false,
        false,
        "/",
        0,
        Err(DIRECTORY_UNOBTAINABLE),
    ),
    ("//.", false, false, false, "/", 1, Ok(())),
    ("/ ..", false, false, false, "/ ..", 4, Ok(())),
    ("/.. /", false, false, false, "/.. ", 4, Ok(())),
    ("/. /.", false, false, false, "/. ", 3, Ok(())),
    (
        "/aa/bb/cc/dd/./.././../..",
        false,
        false,
        false,
        "/aa",
        3,
        Ok(()),
    ),
    (
        "/aa/bb/cc/dd/./.././../../..",
        false,
        false,
        false,
        "/",
        1,
        Ok(()),
    ),
    (
        "/./aa/./bb/./cc/./dd/.",
        false,
        false,
        false,
        "/aa/bb/cc/dd",
        12,
        Ok(()),
    ),
    ("/aa\\bb/cc", false, false, false, "/aa\\bb/cc", 9, Ok(())),
    ("/aa\\bb/cc", false, false, false, "/aa\\bb/cc", 9, Ok(())),
    (
        "/a|/bb/cc",
        false,
        false,
        false,
        "/",
        0,
        Err(INVALID_CHARACTER),
    ),
    (
        "/>a/bb/cc",
        false,
        false,
        false,
        "/",
        0,
        Err(INVALID_CHARACTER),
    ),
    (
        "/aa/.</cc",
        false,
        false,
        false,
        "/aa/",
        0,
        Err(INVALID_CHARACTER),
    ),
    (
        "/aa/..</cc",
        false,
        false,
        false,
        "/aa/",
        0,
        Err(INVALID_CHARACTER),
    ),
    (
        "\\\\aa/bb/cc",
        false,
        false,
        false,
        "",
        0,
        Err(INVALID_PATH_FORMAT),
    ),
    (
        "\\\\aa\\bb\\cc",
        false,
        false,
        false,
        "",
        0,
        Err(INVALID_PATH_FORMAT),
    ),
    ("/aa/bb/..\\cc", false, false, false, "/aa/cc", 6, Ok(())),
    ("/aa/bb\\..\\cc", false, false, false, "/aa/cc", 6, Ok(())),
    ("/aa/bb\\..", false, false, false, "/aa", 3, Ok(())),
    ("/aa\\bb/../cc", false, false, false, "/cc", 3, Ok(())),
];

#[test]
fn normalizer_normalizes() {
    for &(path, is_windows_path, is_drive_relative, all_characters, normalized, length, expected) in
        NORMALIZED
    {
        let options = Options {
            is_windows_path,
            is_drive_relative,
            all_characters,
            replace_backslashes: false,
        };
        let (result, buffer) = normalize_component(path, DEFAULT_BUFFER_SIZE, options);
        let written = check(path, (result, &buffer), (expected, normalized));
        if expected.is_ok() {
            assert_eq!(written, length, "{path:?}");
        }
    }
}

const NORMALIZED_SMALL_BUFFER: &[(&str, usize, &str, usize, Result)] = &[
    ("/aa/bb/cc/", 7, "/aa/bb", 6, Err(TOO_LONG_PATH)),
    ("/aa/bb/cc/", 8, "/aa/bb/", 7, Err(TOO_LONG_PATH)),
    ("/aa/bb/cc/", 9, "/aa/bb/c", 8, Err(TOO_LONG_PATH)),
    ("/aa/bb/cc/", 10, "/aa/bb/cc", 9, Ok(())),
    ("/aa/bb/cc", 9, "/aa/bb/c", 8, Err(TOO_LONG_PATH)),
    ("/aa/bb/cc", 10, "/aa/bb/cc", 9, Ok(())),
    ("/./aa/./bb/./cc", 9, "/aa/bb/c", 8, Err(TOO_LONG_PATH)),
    ("/./aa/./bb/./cc", 10, "/aa/bb/cc", 9, Ok(())),
    ("/aa/bb/cc/../../..", 9, "/aa/bb/c", 8, Err(TOO_LONG_PATH)),
    ("/aa/bb/cc/../../..", 10, "/aa/bb/cc", 9, Err(TOO_LONG_PATH)),
    ("/aa/bb/.", 7, "/aa/bb", 6, Err(TOO_LONG_PATH)),
    ("/aa/bb/./", 7, "/aa/bb", 6, Err(TOO_LONG_PATH)),
    ("/aa/bb/..", 8, "/aa", 3, Ok(())),
    ("/aa/bb", 1, "", 0, Err(TOO_LONG_PATH)),
    ("/aa/bb", 2, "/", 1, Err(TOO_LONG_PATH)),
    ("/aa/bb", 3, "/a", 2, Err(TOO_LONG_PATH)),
    ("aa/bb", 1, "", 0, Err(INVALID_PATH_FORMAT)),
];

#[test]
fn normalizer_stops_at_the_end_of_the_buffer() {
    for &(path, size, normalized, length, expected) in NORMALIZED_SMALL_BUFFER {
        let (result, buffer) = normalize_component(path, size, Options::default());
        let written = check(path, (result, &buffer), (expected, normalized));
        if matches!(expected, Ok(()) | Err(TOO_LONG_PATH)) {
            assert_eq!(written, length, "{path:?}");
        }
    }
}

const IS_NORMALIZED: &[(&str, bool, bool, usize, Result)] = &[
    ("/aa/bb/c/", false, false, 9, Ok(())),
    ("aa/bb/c/", false, false, 0, Err(INVALID_PATH_FORMAT)),
    ("aa/bb/c/", false, false, 0, Err(INVALID_PATH_FORMAT)),
    ("mount:a/b", false, false, 0, Err(INVALID_PATH_FORMAT)),
    ("mo|unt:a/b", true, false, 0, Err(INVALID_PATH_FORMAT)),
    ("/aa/bb/../..", false, false, 0, Ok(())),
    ("/aa/bb/../../..", false, false, 0, Ok(())),
    ("/aa/bb/../../..", false, false, 0, Ok(())),
    ("aa/bb/../../..", false, false, 0, Err(INVALID_PATH_FORMAT)),
    ("aa/bb/../../..", false, false, 0, Err(INVALID_PATH_FORMAT)),
    ("mount:a/b", true, false, 0, Err(INVALID_PATH_FORMAT)),
    ("/a|/bb/cc", true, true, 9, Ok(())),
    ("/>a/bb/cc", true, true, 9, Ok(())),
    ("/aa/.</cc", true, true, 9, Ok(())),
    ("/aa/..</cc", true, true, 10, Ok(())),
    ("", false, false, 0, Err(INVALID_PATH_FORMAT)),
    ("/", false, true, 1, Ok(())),
    ("/.", false, false, 2, Ok(())),
    ("/./", false, false, 0, Ok(())),
    ("/..", false, false, 3, Ok(())),
    ("//.", false, false, 0, Ok(())),
    ("/ ..", false, true, 4, Ok(())),
    ("/.. /", false, false, 5, Ok(())),
    ("/. /.", false, false, 5, Ok(())),
    ("/aa/bb/cc/dd/./.././../..", false, false, 0, Ok(())),
    ("/aa/bb/cc/dd/./.././../../..", false, false, 0, Ok(())),
    ("/./aa/./bb/./cc/./dd/.", false, false, 0, Ok(())),
    ("/aa\\bb/cc", false, true, 9, Ok(())),
    ("/aa\\bb/cc", false, true, 9, Ok(())),
    ("/a|/bb/cc", false, false, 0, Err(INVALID_CHARACTER)),
    ("/>a/bb/cc", false, false, 0, Err(INVALID_CHARACTER)),
    ("/aa/.</cc", false, false, 0, Err(INVALID_CHARACTER)),
    ("/aa/..</cc", false, false, 0, Err(INVALID_CHARACTER)),
    ("\\\\aa/bb/cc", false, false, 0, Err(INVALID_PATH_FORMAT)),
    ("\\\\aa\\bb\\cc", false, false, 0, Err(INVALID_PATH_FORMAT)),
    ("/aa/bb/..\\cc", false, true, 12, Ok(())),
    ("/aa/bb\\..\\cc", false, true, 12, Ok(())),
    ("/aa/bb\\..", false, true, 9, Ok(())),
    ("/aa\\bb/../cc", false, false, 0, Ok(())),
];

#[test]
fn normalizer_checks() {
    for &(path, all_characters, normalized, length, expected) in IS_NORMALIZED {
        let result = normalizer::is_normalized(path.as_bytes(), all_characters);
        assert_eq!(result.map(drop), expected, "{path:?}");
        if let Ok(result) = result {
            assert_eq!(result, normalized.then_some(length), "{path:?}");
        }
    }
}

fn flags(description: &str) -> PathFlags {
    description
        .chars()
        .map(|flag| match flag {
            'B' => PathFlags::BACKSLASH,
            'E' => PathFlags::EMPTY_PATH,
            'M' => PathFlags::MOUNT_NAME,
            'R' => PathFlags::RELATIVE_PATH,
            'W' => PathFlags::WINDOWS_PATH,
            'C' => PathFlags::ALL_CHARACTERS,
            _ => unreachable!(),
        })
        .collect()
}

const FORMATTED: &[(&str, &str, &str, Result)] = &[
    ("", "", "", Err(INVALID_PATH_FORMAT)),
    ("", "E", "", Ok(())),
    ("/aa/bb/../cc", "E", "/aa/cc", Ok(())),
    ("mount:/aa/bb", "", "", Err(INVALID_PATH_FORMAT)),
    ("mount:/aa/bb", "W", "", Err(INVALID_PATH_FORMAT)),
    ("mount:/aa/bb", "M", "mount:/aa/bb", Ok(())),
    ("mount:/aa/./bb", "M", "mount:/aa/bb", Ok(())),
    ("mount:\\aa\\bb", "M", "mount:", Err(INVALID_PATH_FORMAT)),
    ("m:/aa/bb", "M", "", Err(INVALID_PATH_FORMAT)),
    ("mo>unt:/aa/bb", "M", "", Err(INVALID_CHARACTER)),
    ("moun?t:/aa/bb", "M", "", Err(INVALID_CHARACTER)),
    ("mo&unt:/aa/bb", "M", "mo&unt:/aa/bb", Ok(())),
    ("/aa/./bb", "M", "/aa/bb", Ok(())),
    ("mount/aa/./bb", "M", "", Err(INVALID_PATH_FORMAT)),
    ("c:/aa/bb", "", "", Err(INVALID_PATH_FORMAT)),
    ("c:\\aa\\bb", "", "", Err(INVALID_CHARACTER)),
    ("\\\\host\\share", "", "", Err(INVALID_CHARACTER)),
    ("\\\\.\\c:\\", "", "", Err(INVALID_CHARACTER)),
    ("\\\\.\\c:/aa/bb/.", "", "", Err(INVALID_CHARACTER)),
    ("\\\\?\\c:\\", "", "", Err(INVALID_CHARACTER)),
    (
        "mount:\\\\host\\share\\aa\\bb",
        "M",
        "mount:",
        Err(INVALID_CHARACTER),
    ),
    (
        "mount:\\\\host/share\\aa\\bb",
        "M",
        "mount:",
        Err(INVALID_CHARACTER),
    ),
    ("c:\\aa\\..\\..\\..\\bb", "W", "c:/bb", Ok(())),
    (
        "mount:/\\\\aa\\..\\bb",
        "MW",
        "mount:",
        Err(INVALID_PATH_FORMAT),
    ),
    ("mount:/c:\\aa\\..\\bb", "MW", "mount:c:/bb", Ok(())),
    ("mount:/aa/bb", "MW", "mount:/aa/bb", Ok(())),
    ("/mount:/aa/bb", "MW", "/", Err(INVALID_CHARACTER)),
    ("/mount:/aa/bb", "W", "/", Err(INVALID_CHARACTER)),
    ("a:aa/../bb", "MW", "a:aa/bb", Ok(())),
    ("a:aa\\..\\bb", "MW", "a:aa/bb", Ok(())),
    ("/a:aa\\..\\bb", "W", "/", Err(INVALID_CHARACTER)),
    ("\\\\?\\c:\\.\\aa", "W", "\\\\?\\c:/aa", Ok(())),
    ("\\\\.\\c:\\.\\aa", "W", "\\\\.\\c:/aa", Ok(())),
    (
        "\\\\.\\mount:\\.\\aa",
        "W",
        "\\\\./",
        Err(INVALID_CHARACTER),
    ),
    ("\\\\./.\\aa", "W", "\\\\./aa", Ok(())),
    ("\\\\/aa", "W", "", Err(INVALID_PATH_FORMAT)),
    ("\\\\\\aa", "W", "", Err(INVALID_PATH_FORMAT)),
    ("\\\\", "W", "/", Ok(())),
    ("\\\\host\\share", "W", "\\\\host\\share/", Ok(())),
    ("\\\\host\\share\\path", "W", "\\\\host\\share/path", Ok(())),
    (
        "\\\\host\\share\\path\\aa\\bb\\..\\cc\\.",
        "W",
        "\\\\host\\share/path/aa/cc",
        Ok(()),
    ),
    ("\\\\host\\", "W", "", Err(INVALID_PATH_FORMAT)),
    ("\\\\ho$st\\share\\path", "W", "", Err(INVALID_CHARACTER)),
    ("\\\\host:\\share\\path", "W", "", Err(INVALID_CHARACTER)),
    ("\\\\..\\share\\path", "W", "", Err(INVALID_PATH_FORMAT)),
    ("\\\\host\\s:hare\\path", "W", "", Err(INVALID_CHARACTER)),
    ("\\\\host\\.\\path", "W", "", Err(INVALID_PATH_FORMAT)),
    ("\\\\host\\..\\path", "W", "", Err(INVALID_PATH_FORMAT)),
    ("\\\\host\\sha:re", "W", "", Err(INVALID_CHARACTER)),
    (".\\\\host\\share", "RW", "..\\\\host\\share/", Ok(())),
    ("./aa/bb", "", "", Err(INVALID_PATH_FORMAT)),
    ("./aa/bb/../cc", "R", "./aa/cc", Ok(())),
    (".\\aa/bb/../cc", "R", "..", Err(INVALID_CHARACTER)),
    (".", "R", ".", Ok(())),
    ("../aa/bb", "R", "", Err(DIRECTORY_UNOBTAINABLE)),
    ("/aa/./bb", "R", "/aa/bb", Ok(())),
    ("mount:./aa/bb", "MR", "mount:./aa/bb", Ok(())),
    ("mount:./aa/./bb", "MR", "mount:./aa/bb", Ok(())),
    ("mount:./aa/bb", "M", "mount:", Err(INVALID_PATH_FORMAT)),
    ("\\aa\\bb\\..\\cc", "", "", Err(INVALID_PATH_FORMAT)),
    ("\\aa\\bb\\..\\cc", "B", "", Err(INVALID_PATH_FORMAT)),
    ("/aa\\bb\\..\\cc", "", "", Err(INVALID_CHARACTER)),
    ("/aa\\bb\\..\\cc", "B", "/cc", Ok(())),
    ("/aa\\bb\\cc", "", "", Err(INVALID_CHARACTER)),
    ("/aa\\bb\\cc", "B", "/aa\\bb\\cc", Ok(())),
    (
        "\\\\host\\share\\path\\aa\\bb\\cc",
        "W",
        "\\\\host\\share/path/aa/bb/cc",
        Ok(()),
    ),
    (
        "\\\\host\\share\\path\\aa\\bb\\cc",
        "WB",
        "\\\\host\\share/path/aa/bb/cc",
        Ok(()),
    ),
    (
        "/aa/bb\\../cc/..\\dd\\..\\ee/..",
        "",
        "",
        Err(INVALID_CHARACTER),
    ),
    ("/aa/bb\\../cc/..\\dd\\..\\ee/..", "B", "/aa", Ok(())),
    ("/aa/b:b/cc", "", "/aa/", Err(INVALID_CHARACTER)),
    ("/aa/b*b/cc", "", "/aa/", Err(INVALID_CHARACTER)),
    ("/aa/b?b/cc", "", "/aa/", Err(INVALID_CHARACTER)),
    ("/aa/b<b/cc", "", "/aa/", Err(INVALID_CHARACTER)),
    ("/aa/b>b/cc", "", "/aa/", Err(INVALID_CHARACTER)),
    ("/aa/b|b/cc", "", "/aa/", Err(INVALID_CHARACTER)),
    ("/aa/b:b/cc", "C", "/aa/b:b/cc", Ok(())),
    ("/aa/b*b/cc", "C", "/aa/b*b/cc", Ok(())),
    ("/aa/b?b/cc", "C", "/aa/b?b/cc", Ok(())),
    ("/aa/b<b/cc", "C", "/aa/b<b/cc", Ok(())),
    ("/aa/b>b/cc", "C", "/aa/b>b/cc", Ok(())),
    ("/aa/b|b/cc", "C", "/aa/b|b/cc", Ok(())),
    ("/aa/b'b/cc", "", "/aa/b'b/cc", Ok(())),
    ("/aa/b\"b/cc", "", "/aa/b\"b/cc", Ok(())),
    ("/aa/b(b/cc", "", "/aa/b(b/cc", Ok(())),
    ("/aa/b)b/cc", "", "/aa/b)b/cc", Ok(())),
    ("/aa/b'b/cc", "C", "/aa/b'b/cc", Ok(())),
    ("/aa/b\"b/cc", "C", "/aa/b\"b/cc", Ok(())),
    ("/aa/b(b/cc", "C", "/aa/b(b/cc", Ok(())),
    ("/aa/b)b/cc", "C", "/aa/b)b/cc", Ok(())),
    ("mount:/aa/b<b/cc", "MC", "mount:/aa/b<b/cc", Ok(())),
    ("mo>unt:/aa/bb/cc", "MC", "", Err(INVALID_CHARACTER)),
    ("mount:./aa/bb", "WRM", "mount:./aa/bb", Ok(())),
    ("mount:./aa/bb\\cc/dd", "WRM", "mount:./aa/bb/cc/dd", Ok(())),
    (
        "mount:./aa/bb\\cc/dd",
        "WRMB",
        "mount:./aa/bb/cc/dd",
        Ok(()),
    ),
    (
        "mount:./.c:/aa/bb",
        "RM",
        "mount:./",
        Err(INVALID_CHARACTER),
    ),
    ("mount:.c:/aa/bb", "WRM", "mount:./", Err(INVALID_CHARACTER)),
    (
        "mount:./cc:/aa/bb",
        "WRM",
        "mount:./",
        Err(INVALID_CHARACTER),
    ),
    (
        "mount:./\\\\host\\share/aa/bb",
        "MW",
        "mount:",
        Err(INVALID_PATH_FORMAT),
    ),
    (
        "mount:./\\\\host\\share/aa/bb",
        "WRM",
        "mount:.\\\\host\\share/aa/bb",
        Ok(()),
    ),
    (
        "mount:.\\\\host\\share/aa/bb",
        "WRM",
        "mount:..\\\\host\\share/aa/bb",
        Ok(()),
    ),
    (
        "mount:..\\\\host\\share/aa/bb",
        "WRM",
        "mount:.",
        Err(DIRECTORY_UNOBTAINABLE),
    ),
    (
        ".\\\\host\\share/aa/bb",
        "WRM",
        "..\\\\host\\share/aa/bb",
        Ok(()),
    ),
    (
        "..\\\\host\\share/aa/bb",
        "WRM",
        ".",
        Err(DIRECTORY_UNOBTAINABLE),
    ),
    (
        "mount:\\\\host\\share/aa/bb",
        "MW",
        "mount:\\\\host\\share/aa/bb",
        Ok(()),
    ),
    ("mount:\\aa\\bb", "BM", "mount:", Err(INVALID_PATH_FORMAT)),
    ("mount:/aa\\bb", "BM", "mount:/aa\\bb", Ok(())),
    (".//aa/bb", "RW", "./aa/bb", Ok(())),
    ("./aa/bb", "R", "./aa/bb", Ok(())),
    ("./c:/aa/bb", "RW", "./", Err(INVALID_CHARACTER)),
    (
        "mount:./aa/b:b\\cc/dd",
        "WRMBC",
        "mount:./aa/b:b/cc/dd",
        Ok(()),
    ),
];

const FORMATTED_SMALL_BUFFER: &[(&str, &str, &str, Result, usize)] = &[
    ("/aa/bb", "M", "", Err(TOO_LONG_PATH), 1),
    ("mount:/aa/bb", "MR", "", Err(TOO_LONG_PATH), 6),
    ("mount:/aa/bb", "MR", "mount:", Err(TOO_LONG_PATH), 7),
    ("aa/bb", "MR", "./", Err(TOO_LONG_PATH), 3),
    (
        "\\\\host\\share",
        "W",
        "\\\\host\\share",
        Err(TOO_LONG_PATH),
        13,
    ),
];

#[test]
fn formatter_normalizes() {
    let sizes = FORMATTED
        .iter()
        .map(|&(path, flags, normalized, result)| {
            (path, flags, normalized, result, DEFAULT_BUFFER_SIZE)
        })
        .chain(FORMATTED_SMALL_BUFFER.iter().copied());
    for (path, description, normalized, expected, size) in sizes {
        let mut buffer = std::vec![0xCC; size];
        let result = normalize(&mut buffer, path.as_bytes(), flags(description));
        let written = check(path, (result.map(drop), &buffer), (expected, normalized));
        if let Ok(length) = result {
            assert_eq!(length, written, "{path:?}");
        }
    }
}

const IS_FORMATTED: &[(&str, &str, bool, usize, Result)] = &[
    ("", "", false, 0, Err(INVALID_PATH_FORMAT)),
    ("", "E", true, 0, Ok(())),
    ("/aa/bb/../cc", "E", false, 0, Ok(())),
    ("mount:/aa/bb", "", false, 0, Err(INVALID_PATH_FORMAT)),
    ("mount:/aa/bb", "W", false, 0, Err(INVALID_PATH_FORMAT)),
    ("mount:/aa/bb", "M", true, 12, Ok(())),
    ("mount:/aa/./bb", "M", false, 6, Ok(())),
    ("mount:\\aa\\bb", "M", false, 0, Err(INVALID_PATH_FORMAT)),
    ("m:/aa/bb", "M", false, 0, Err(INVALID_PATH_FORMAT)),
    ("mo>unt:/aa/bb", "M", false, 0, Err(INVALID_CHARACTER)),
    ("moun?t:/aa/bb", "M", false, 0, Err(INVALID_CHARACTER)),
    ("mo&unt:/aa/bb", "M", true, 13, Ok(())),
    ("/aa/./bb", "M", false, 0, Ok(())),
    ("mount/aa/./bb", "M", false, 0, Err(INVALID_PATH_FORMAT)),
    ("c:/aa/bb", "", false, 0, Err(INVALID_PATH_FORMAT)),
    ("c:\\aa\\bb", "", false, 0, Err(INVALID_PATH_FORMAT)),
    ("\\\\host\\share", "", false, 0, Err(INVALID_PATH_FORMAT)),
    ("\\\\.\\c:\\", "", false, 0, Err(INVALID_PATH_FORMAT)),
    ("\\\\.\\c:/aa/bb/.", "", false, 0, Err(INVALID_PATH_FORMAT)),
    ("\\\\?\\c:\\", "", false, 0, Err(INVALID_PATH_FORMAT)),
    (
        "mount:\\\\host\\share\\aa\\bb",
        "M",
        false,
        0,
        Err(INVALID_PATH_FORMAT),
    ),
    (
        "mount:\\\\host/share\\aa\\bb",
        "M",
        false,
        0,
        Err(INVALID_PATH_FORMAT),
    ),
    ("c:\\aa\\..\\..\\..\\bb", "W", false, 0, Ok(())),
    ("mount:/\\\\aa\\..\\bb", "MW", false, 0, Ok(())),
    ("mount:/c:\\aa\\..\\bb", "MW", false, 0, Ok(())),
    ("mount:/aa/bb", "MW", true, 12, Ok(())),
    ("/mount:/aa/bb", "MW", false, 0, Err(INVALID_CHARACTER)),
    ("/mount:/aa/bb", "W", false, 0, Err(INVALID_CHARACTER)),
    ("a:aa/../bb", "MW", false, 8, Ok(())),
    ("a:aa\\..\\bb", "MW", false, 0, Ok(())),
    ("/a:aa\\..\\bb", "W", false, 0, Ok(())),
    ("\\\\?\\c:\\.\\aa", "W", false, 0, Ok(())),
    ("\\\\.\\c:\\.\\aa", "W", false, 0, Ok(())),
    ("\\\\.\\mount:\\.\\aa", "W", false, 0, Ok(())),
    ("\\\\./.\\aa", "W", false, 0, Ok(())),
    ("\\\\/aa", "W", false, 0, Err(INVALID_PATH_FORMAT)),
    ("\\\\\\aa", "W", false, 0, Err(INVALID_PATH_FORMAT)),
    ("\\\\", "W", false, 0, Ok(())),
    ("\\\\host\\share", "W", false, 0, Ok(())),
    ("\\\\host\\share\\path", "W", false, 0, Ok(())),
    (
        "\\\\host\\share\\path\\aa\\bb\\..\\cc\\.",
        "W",
        false,
        0,
        Ok(()),
    ),
    ("\\\\host\\", "W", false, 0, Err(INVALID_PATH_FORMAT)),
    (
        "\\\\ho$st\\share\\path",
        "W",
        false,
        0,
        Err(INVALID_CHARACTER),
    ),
    (
        "\\\\host:\\share\\path",
        "W",
        false,
        0,
        Err(INVALID_CHARACTER),
    ),
    (
        "\\\\..\\share\\path",
        "W",
        false,
        0,
        Err(INVALID_PATH_FORMAT),
    ),
    (
        "\\\\host\\s:hare\\path",
        "W",
        false,
        0,
        Err(INVALID_CHARACTER),
    ),
    ("\\\\host\\.\\path", "W", false, 0, Err(INVALID_PATH_FORMAT)),
    (
        "\\\\host\\..\\path",
        "W",
        false,
        0,
        Err(INVALID_PATH_FORMAT),
    ),
    ("\\\\host\\sha:re", "W", false, 0, Err(INVALID_CHARACTER)),
    (".\\\\host\\share", "RW", false, 0, Ok(())),
    ("./aa/bb", "", false, 0, Err(INVALID_PATH_FORMAT)),
    ("./aa/bb/../cc", "R", false, 1, Ok(())),
    (".\\aa/bb/../cc", "R", false, 0, Ok(())),
    (".", "R", true, 1, Ok(())),
    ("../aa/bb", "R", false, 0, Err(DIRECTORY_UNOBTAINABLE)),
    ("/aa/./bb", "R", false, 0, Ok(())),
    ("mount:./aa/bb", "MR", true, 13, Ok(())),
    ("mount:./aa/./bb", "MR", false, 7, Ok(())),
    ("mount:./aa/bb", "M", false, 0, Err(INVALID_PATH_FORMAT)),
    ("\\aa\\bb\\..\\cc", "", false, 0, Err(INVALID_PATH_FORMAT)),
    ("\\aa\\bb\\..\\cc", "B", false, 0, Err(INVALID_PATH_FORMAT)),
    ("/aa\\bb\\..\\cc", "", false, 0, Err(INVALID_CHARACTER)),
    ("/aa\\bb\\..\\cc", "B", false, 0, Ok(())),
    ("/aa\\bb\\cc", "", false, 0, Err(INVALID_CHARACTER)),
    ("/aa\\bb\\cc", "B", true, 9, Ok(())),
    ("\\\\host\\share\\path\\aa\\bb\\cc", "W", false, 0, Ok(())),
    ("\\\\host\\share\\path\\aa\\bb\\cc", "WB", false, 0, Ok(())),
    (
        "/aa/bb\\../cc/..\\dd\\..\\ee/..",
        "",
        false,
        0,
        Err(INVALID_CHARACTER),
    ),
    ("/aa/bb\\../cc/..\\dd\\..\\ee/..", "B", false, 0, Ok(())),
    ("/aa/b:b/cc", "", false, 0, Err(INVALID_CHARACTER)),
    ("/aa/b*b/cc", "", false, 0, Err(INVALID_CHARACTER)),
    ("/aa/b?b/cc", "", false, 0, Err(INVALID_CHARACTER)),
    ("/aa/b<b/cc", "", false, 0, Err(INVALID_CHARACTER)),
    ("/aa/b>b/cc", "", false, 0, Err(INVALID_CHARACTER)),
    ("/aa/b|b/cc", "", false, 0, Err(INVALID_CHARACTER)),
    ("/aa/b:b/cc", "C", true, 10, Ok(())),
    ("/aa/b*b/cc", "C", true, 10, Ok(())),
    ("/aa/b?b/cc", "C", true, 10, Ok(())),
    ("/aa/b<b/cc", "C", true, 10, Ok(())),
    ("/aa/b>b/cc", "C", true, 10, Ok(())),
    ("/aa/b|b/cc", "C", true, 10, Ok(())),
    ("/aa/b'b/cc", "", true, 10, Ok(())),
    ("/aa/b\"b/cc", "", true, 10, Ok(())),
    ("/aa/b(b/cc", "", true, 10, Ok(())),
    ("/aa/b)b/cc", "", true, 10, Ok(())),
    ("/aa/b'b/cc", "C", true, 10, Ok(())),
    ("/aa/b\"b/cc", "C", true, 10, Ok(())),
    ("/aa/b(b/cc", "C", true, 10, Ok(())),
    ("/aa/b)b/cc", "C", true, 10, Ok(())),
    ("mount:/aa/b<b/cc", "MC", true, 16, Ok(())),
    ("mo>unt:/aa/bb/cc", "MC", false, 0, Err(INVALID_CHARACTER)),
    ("mount:./aa/bb", "WRM", true, 13, Ok(())),
    ("mount:./aa/bb\\cc/dd", "WRM", false, 0, Ok(())),
    ("mount:./aa/bb\\cc/dd", "WRMB", true, 19, Ok(())),
    ("mount:./.c:/aa/bb", "RM", false, 0, Err(INVALID_CHARACTER)),
    ("mount:.c:/aa/bb", "WRM", false, 0, Ok(())),
    ("mount:./cc:/aa/bb", "WRM", false, 0, Err(INVALID_CHARACTER)),
    (
        "mount:./\\\\host\\share/aa/bb",
        "MW",
        false,
        0,
        Err(INVALID_PATH_FORMAT),
    ),
    ("mount:./\\\\host\\share/aa/bb", "WRM", false, 0, Ok(())),
    ("mount:.\\\\host\\share/aa/bb", "WRM", false, 0, Ok(())),
    ("mount:..\\\\host\\share/aa/bb", "WRM", false, 0, Ok(())),
    (".\\\\host\\share/aa/bb", "WRM", false, 0, Ok(())),
    ("..\\\\host\\share/aa/bb", "WRM", false, 0, Ok(())),
    ("mount:\\\\host\\share/aa/bb", "MW", true, 24, Ok(())),
    ("mount:\\aa\\bb", "BM", false, 0, Err(INVALID_PATH_FORMAT)),
    ("mount:/aa\\bb", "BM", true, 12, Ok(())),
    (".//aa/bb", "RW", false, 1, Ok(())),
    ("./aa/bb", "R", true, 7, Ok(())),
    ("./c:/aa/bb", "RW", false, 0, Err(INVALID_CHARACTER)),
    ("mount:./aa/b:b\\cc/dd", "WRMBC", true, 20, Ok(())),
];

#[test]
fn formatter_checks() {
    for &(path, description, normalized, length, expected) in IS_FORMATTED {
        let result = is_normalized(path.as_bytes(), flags(description));
        assert_eq!(result.map(drop), expected, "{path:?}");
        if let Ok(result) = result {
            assert_eq!(result, normalized.then_some(length), "{path:?}");
        }
    }
}

fn path(text: &str) -> PathBuf {
    PathBuf::new(text.as_bytes(), PathFlags::all()).unwrap()
}

#[test]
fn text_must_be_utf8() {
    for text in [&b"/a\xFF"[..], b"/\xC0\xAF", b"/\xED\xA0\x80", b"/\xE3\x81"] {
        assert_eq!(
            is_normalized(text, PathFlags::all()),
            Err(INVALID_PATH_FORMAT)
        );
        assert_eq!(
            PathBuf::new(text, PathFlags::all()),
            Err(INVALID_PATH_FORMAT)
        );
    }
    assert_eq!(
        is_normalized("/\u{3042}".as_bytes(), PathFlags::empty()),
        Ok(Some(4))
    );
}

#[test]
fn text_ends_at_the_first_zero_byte() {
    let path = PathBuf::new(b"/a/./b\0/../..", PathFlags::empty()).unwrap();
    assert_eq!(path.as_path(), Path::from_static("/a/b"));
    assert_eq!(Path::fixed(b"/a\0/.."), Ok(Path::from_static("/a")));
}

#[test]
fn fixed_paths_must_be_normalized() {
    assert_eq!(Path::fixed(b"/a/b").map(Path::len), Ok(4));
    assert_eq!(Path::fixed(b"/a/../b"), Err(INVALID_PATH_FORMAT));
    assert_eq!(Path::fixed(b"a"), Err(INVALID_PATH_FORMAT));
    assert_eq!(Path::fixed(b"/a:"), Err(INVALID_CHARACTER));

    assert_eq!(
        PathBuf::of_save_data(0x1234).unwrap().to_string(),
        "/0000000000001234"
    );
    assert_eq!(
        PathBuf::of_save_data_meta(1).unwrap().to_string(),
        "/00000001.meta"
    );
    assert_eq!(
        PathBuf::of_save_data_meta_directory(0x8000_0000_0000_0001)
            .unwrap()
            .to_string(),
        "/saveMeta/8000000000000001"
    );
}

#[test]
fn a_slash_before_backslashes_at_the_start_does_not_give_an_empty_component() {
    let flags = PathFlags::RELATIVE_PATH | PathFlags::BACKSLASH;
    assert_eq!(PathBuf::new(b"\\aa\\..\\b", flags), Err(NOT_NORMALIZED));
}

#[test]
fn replacements() {
    let windows = PathFlags::MOUNT_NAME | PathFlags::WINDOWS_PATH;
    let text = |path: Result<PathBuf>| path.unwrap().to_string();

    let path = PathBuf::with_replaced_backslashes(b"\\a\\b", PathFlags::empty());
    assert_eq!(text(path), "/a/b");
    let path = PathBuf::with_replaced_slashes(b"//server/share/a//b", windows);
    assert_eq!(text(path), r"\\server\share/a/b");
    let path = PathBuf::with_replaced_unc(b"@Host://server/share/a", windows);
    assert_eq!(text(path), r"@Host:\\server\share/a");
    let path = PathBuf::with_replaced_unc(b"//server/share/a", windows);
    assert_eq!(text(path), r"\\server\share/a");
    let path = PathBuf::with_replaced_unc(b"/a//b", PathFlags::empty());
    assert_eq!(text(path), "/a/b");
}

#[test]
fn any_start() {
    assert_eq!(PathBuf::any(b"a/./b").unwrap().to_string(), "./a/b");
    assert_eq!(PathBuf::any(b"C:\\a").unwrap().to_string(), "C:/a");
    assert_eq!(PathBuf::any(b"/a//b").unwrap().to_string(), "/a/b");
    assert_eq!(PathBuf::any(b"/.."), Err(DIRECTORY_UNOBTAINABLE));
}

#[test]
fn children() {
    let mut path = PathBuf::EMPTY;
    path.append_child(b"").unwrap();
    assert_eq!(path, PathBuf::EMPTY);
    path.append_child(b"/").unwrap();
    assert_eq!(path.as_path(), Path::ROOT);
    path.append_child(b"/").unwrap();
    path.append_child(b"a").unwrap();
    path.append_child(b"/b/c:").unwrap();
    assert_eq!(path.to_string(), "/a/b/c:");

    for child in [&b".."[..], b"d/../..", b"d//e", b"//", b".", b"d/"] {
        assert_eq!(path.append_child(child), Err(NOT_NORMALIZED));
        assert_eq!(path.to_string(), "/a/b/c:");
    }

    path.remove_child().unwrap();
    assert_eq!(path.to_string(), "/a/b");
    path.remove_child().unwrap();
    path.remove_child().unwrap();
    assert_eq!(path.as_path(), Path::ROOT);
    assert_eq!(path.append_child(b".."), Err(NOT_NORMALIZED));
    assert_eq!(path.as_path(), Path::ROOT);
    assert_eq!(path.remove_child(), Err(NOT_IMPLEMENTED));
}

#[test]
fn joined_paths() {
    let child = Path::from_static("/b");
    assert_eq!(
        Path::from_static("/a").join(child).unwrap().to_string(),
        "/a/b"
    );
    assert_eq!(Path::ROOT.join(child).unwrap().to_string(), "/b");
    assert_eq!(Path::EMPTY.join(child).unwrap().to_string(), "/b");
    assert_eq!(child.join(Path::ROOT).unwrap().to_string(), "/b");
    assert_eq!(child.join(Path::EMPTY).unwrap().to_string(), "/b");
}

#[test]
fn prefixes_start_at_the_root() {
    let prefixes = |text: &str| -> Vec<_> {
        let path = path(text);
        path.as_path()
            .prefixes()
            .map(|path| path.to_string())
            .collect()
    };
    assert_eq!(prefixes("/"), ["/"]);
    assert_eq!(prefixes("/ab/c"), ["/", "/ab", "/ab/c"]);
    assert_eq!(prefixes("ab/c"), [".", "./ab", "./ab/c"]);
    assert_eq!(prefixes("C:/ab/c"), ["C:/", "C:/ab", "C:/ab/c"]);
    assert_eq!(prefixes(r"\\ab\c\d"), [r"\\ab\c/", r"\\ab\c/d"]);
    assert_eq!(prefixes("mount:/ab"), ["mount:/", "mount:/ab"]);
    assert!(prefixes("").is_empty());
}

#[test]
fn drive_roots() {
    assert!(path("C:/").as_path().is_windows_drive_root());
    assert!(!path("C:/a").as_path().is_windows_drive_root());
    assert!(!Path::ROOT.is_windows_drive_root());
}

/// Whatever goes in, no path that comes out leaves its root.
#[test]
fn no_text_leaves_the_root() {
    const BYTES: &[u8] = b"/\\.a:";
    for flags in (0..64).map(PathFlags::from_bits_retain) {
        for length in 0..=5 {
            let mut text = std::vec![0; length];
            for mut number in 0..BYTES.len().pow(length as u32) {
                for byte in &mut text {
                    *byte = BYTES[number % BYTES.len()];
                    number /= BYTES.len();
                }
                if let Ok(path) = PathBuf::new(&text, flags) {
                    let path = path.as_path();
                    assert_eq!(is_normalized(path.as_bytes(), flags), Ok(Some(path.len())));
                    assert!(
                        path.as_bytes()
                            .split(|&byte| byte == b'/')
                            .all(|name| name != b".."),
                        "{path}"
                    );
                }
            }
        }
    }
}

#[test]
fn relative_paths_do_not_become_the_parent() {
    let flags = PathFlags::RELATIVE_PATH | PathFlags::BACKSLASH;
    assert_eq!(PathBuf::new(b".\\a", flags), Err(DIRECTORY_UNOBTAINABLE));
    let flags = PathFlags::RELATIVE_PATH | PathFlags::WINDOWS_PATH;
    assert_eq!(PathBuf::new(b".\\a", flags), Err(DIRECTORY_UNOBTAINABLE));
    assert_eq!(PathBuf::new(br".\\host\share", flags), Err(NOT_NORMALIZED));
}
