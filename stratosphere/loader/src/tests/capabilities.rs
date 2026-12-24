// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What programs may ask for.

use ams_ldr::ProgramInfoFlags;
use ams_results::{Error, Result, ldr};

use super::files::{APPLET, APPLICATION, capability};
use crate::capabilities::{check, force_debug, program_info_flags, set_program_info_flags};

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

fn test(allowed: &[u32], requested: &[u32]) -> Result {
    check(&bytes(allowed), &bytes(requested))
}

/// Checks requests of one kind. Each one comes with the word whether it is allowed.
fn test_all(error: Error, allowed: &[u32], requests: &[(&[u32], bool)]) {
    for (request, is_allowed) in requests {
        let result = if *is_allowed { Ok(()) } else { Err(error) };
        assert_eq!(test(allowed, request), result, "{request:#x?}");
        assert_eq!(test(&[], request), Err(error), "{request:#x?}");
        // Other capabilities do not matter.
        let more = [
            &[u32::MAX, capability(15, 5)],
            allowed,
            &[capability(15, 9)],
        ]
        .concat();
        let request = [&[capability(15, 5), u32::MAX], *request].concat();
        assert_eq!(test(&more, &request), result, "{request:#x?}");
    }
}

#[test]
fn threads_stay_inside_of_their_ranges() {
    let kernel_flags = |first_priority: u32, last_priority, first_core: u32, last_core: u32| {
        let priorities = last_priority | first_priority << 6;
        capability(3, priorities | first_core << 12 | last_core << 20)
    };
    let allowed = [kernel_flags(20, 50, 1, 2), kernel_flags(0, 63, 0, 3)];
    test_all(
        ldr::INVALID_CAPABILITY_KERNEL_FLAGS,
        &allowed,
        &[
            (&[kernel_flags(20, 50, 1, 2)], true),
            (&[kernel_flags(30, 30, 2, 2)], true),
            (&[kernel_flags(19, 50, 1, 2)], false),
            (&[kernel_flags(20, 51, 1, 2)], false),
            (&[kernel_flags(31, 30, 1, 2)], false),
            (&[kernel_flags(20, 50, 0, 2)], false),
            (&[kernel_flags(20, 50, 1, 3)], false),
            (&[kernel_flags(20, 50, 2, 1)], false),
        ],
    );
}

#[test]
fn calls_and_pages_must_be_the_same() {
    for (kind, error) in [
        (4, ldr::INVALID_CAPABILITY_SYSCALL_MASK),
        (7, ldr::INVALID_CAPABILITY_MAP_PAGE),
    ] {
        let allowed = [capability(kind, 0xF0), capability(kind, 0x55)];
        test_all(
            error,
            &allowed,
            &[
                (&[allowed[0]], true),
                (&[allowed[1]], true),
                (&[capability(kind, 0x70)], false),
                (&[capability(kind, 0x55 | 1 << 23)], false),
            ],
        );
    }
}

#[test]
fn versions_and_types_must_be_the_first_ones() {
    for (kind, error) in [
        (13, ldr::INVALID_CAPABILITY_APPLICATION_TYPE),
        (14, ldr::INVALID_CAPABILITY_KERNEL_VERSION),
    ] {
        let allowed = [capability(kind, 1), capability(kind, 2)];
        test_all(
            error,
            &allowed,
            &[(&allowed[..1], true), (&allowed[1..], false)],
        );
    }
}

#[test]
fn physical_memory_stays_inside_of_one_range() {
    const FLAG: u32 = 1 << 24;
    let range = |start, size| [capability(6, start), capability(6, size)];
    let allowed = [
        range(0x100, 0x10_0000),
        range(0x1000, 0x20),
        range(0x2000 | FLAG, 0x20),
    ];
    let error = ldr::INVALID_CAPABILITY_MAP_RANGE;
    test_all(
        error,
        allowed.as_flattened(),
        &[
            (&range(0x1000, 0x20), true),
            (&range(0x1010, 0x10), true),
            (&range(0x1020, 0), true),
            (&range(0xFFF, 0x10), false),
            (&range(0x1010, 0x11), false),
            (&range(0x1021, 0), false),
            (&range(0x2000 | FLAG, 0x20), true),
            (&range(0x2000, 0x20), false),
            (&range(0x2000 | FLAG, 0x20 | FLAG), false),
            (&range(0x100, 0xF_FFFF), false),
            (&range(0x1000, 0x10_0000), false),
            (&range(0x1000, 0x20)[..1], false),
            (&[capability(6, 0x1000), capability(7, 0x20)], false),
            (&[capability(6, 0x1000), u32::MAX], false),
        ],
    );
    // A limit without its size ends the search.
    let broken = [&[capability(6, 0), u32::MAX], allowed.as_flattened()].concat();
    assert_eq!(test(&broken, &range(0x1000, 0x20)), Err(error));
}

#[test]
fn regions_can_be_in_any_place() {
    const READ_ONLY: u32 = 1 << 6;
    let regions = |regions: [u32; 3]| {
        let [first, second, third] = regions;
        [capability(10, first | second << 7 | third << 14)]
    };
    let allowed = [
        regions([1, 2 | READ_ONLY, 0]),
        regions([0, 0, 3 | READ_ONLY]),
    ];
    test_all(
        ldr::INVALID_CAPABILITY_MAP_REGION,
        allowed.as_flattened(),
        &[
            (&regions([1, 0, 0]), true),
            (&regions([0, 0, 1 | READ_ONLY]), true),
            (&regions([3 | READ_ONLY, 2 | READ_ONLY, 1]), true),
            (&regions([2, 0, 0]), false),
            (&regions([1, 1, 3]), false),
            (&regions([4 | READ_ONLY, 0, 0]), false),
        ],
    );
    assert_eq!(test(&[], &regions([0, 0, 0])), Ok(()));
}

#[test]
fn both_interrupts_are_checked() {
    let pair = |first: u32, second: u32| [capability(11, first | second << 10)];
    let error = ldr::INVALID_CAPABILITY_INTERRUPT_PAIR;
    let allowed = [pair(5, 6), pair(7, 0x3FF)];
    test_all(
        error,
        allowed.as_flattened(),
        &[
            (&pair(5, 6), true),
            (&pair(6, 7), true),
            (&pair(7, 0x3FF), true),
            (&pair(8, 5), false),
            (&pair(5, 8), false),
        ],
    );
    let all = [pair(1, 2), pair(0x3FF, 0x3FF)];
    assert_eq!(test(all.as_flattened(), &pair(8, 9)), Ok(()));
}

#[test]
fn handle_tables_have_a_largest_size() {
    let error = ldr::INVALID_CAPABILITY_HANDLE_TABLE;
    let allowed = [capability(15, 0x80), capability(15, 0x200)];
    for (size, result) in [(0, Ok(())), (0x80, Ok(())), (0x81, Err(error))] {
        assert_eq!(test(&allowed, &[capability(15, size)]), result);
        assert_eq!(test(&[], &[capability(15, size)]), Err(error));
    }
}

#[test]
fn only_one_debug_flag_can_be_set() {
    let error = ldr::INVALID_CAPABILITY_DEBUG_FLAGS;
    let all = [capability(16, 7)];
    test_all(
        error,
        &all,
        &[
            (&[capability(16, 0)], true),
            (&[capability(16, 1)], true),
            (&[capability(16, 2)], true),
            (&[capability(16, 4)], true),
            (&[capability(16, 3)], false),
            (&[capability(16, 7)], false),
        ],
    );
    let result = test(&[capability(16, 5)], &[capability(16, 2)]);
    assert_eq!(result, Err(error));
}

#[test]
fn unknown_capabilities_are_refused() {
    for kind in (0..32).filter(|kind| ![3, 4, 6, 7, 10, 11, 13, 14, 15, 16].contains(kind)) {
        let unknown = [(1 << kind) - 1];
        assert_eq!(test(&unknown, &unknown), Err(ldr::UNKNOWN_CAPABILITY));
    }
    assert_eq!(test(&[], &[u32::MAX; 3]), Ok(()));
    // Bytes at the end that are too few do not count.
    assert_eq!(check(&[], &[0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0]), Ok(()));
}

#[test]
fn types_and_debug_flags_become_program_info() {
    let flags = |words: &[u32]| program_info_flags(&bytes(words));
    let (application, debug) = (ProgramInfoFlags::APPLICATION, ProgramInfoFlags::ALLOW_DEBUG);
    assert_eq!(flags(&[]), ProgramInfoFlags::SYSTEM_MODULE);
    assert_eq!(
        flags(&[APPLICATION, capability(16, 1)]),
        application | debug
    );
    assert_eq!(
        flags(&[APPLET, capability(16, 6)]),
        ProgramInfoFlags::APPLET
    );
    assert_eq!(flags(&[capability(13, 3)]), ProgramInfoFlags::SYSTEM_MODULE);
    assert_eq!(flags(&[capability(13, 5)]), application);

    let words = [
        capability(4, 9),
        APPLET,
        capability(16, 3),
        capability(16, 4),
    ];
    let mut data = bytes(&words);
    set_program_info_flags(&mut data, application);
    let expected = [words[0], APPLICATION, capability(16, 2), capability(16, 4)];
    assert_eq!(data, bytes(&expected));
    set_program_info_flags(&mut data, debug);
    let expected = [
        words[0],
        capability(13, 0),
        capability(16, 3),
        capability(16, 5),
    ];
    assert_eq!(data, bytes(&expected));
    force_debug(&mut data);
    let expected = [
        words[0],
        capability(13, 0),
        capability(16, 4),
        capability(16, 4),
    ];
    assert_eq!(data, bytes(&expected));
}
