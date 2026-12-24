// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

extern crate std;

use alloc::vec::Vec;
use alloc::{boxed::Box, vec};
use std::sync::{Mutex, PoisonError};

use ams_fs_mock::MockFileSystem;

use super::*;

const PROGRAM: ProgramId = ProgramId(0x0100_0000_0001_2340);
const FOLDER: &str = "/atmosphere/contents/0100000000012340/cheats";

fn parse(text: &[u8]) -> (bool, Box<CheatList>) {
    let mut cheats = Box::new(CheatList::new());
    cheats.clear();
    (cheats.parse(text, true), cheats)
}

/// Returns the ID, the name, the opcodes and whether the cheat runs.
fn describe(cheats: &CheatList) -> Vec<(u32, &[u8], &[u32], bool)> {
    let describe = |cheat: &'_ CheatEntry| (cheat.cheat_id, cheat.is_enabled());
    let cheats = cheats
        .iter()
        .map(|cheat| (describe(cheat), &cheat.definition));
    cheats
        .map(|((id, is_enabled), cheat)| (id, cheat.name(), cheat.program(), is_enabled))
        .collect()
}

#[test]
fn reads_cheats() {
    let text = b"\xE2\x80";
    assert!(!parse(text).0);
    let text = b"{Setup}\r\n0123abcd 89ABCDEF\x0B\n\n[Two words]\n00000001\n[Empty]\n[]00000002 [[x]00000003";
    let (is_valid, cheats) = parse(text);
    assert!(is_valid);
    let expected: [(u32, &[u8], &[u32], bool); 4] = [
        (0, b"Setup", &[0x0123_ABCD, 0x89AB_CDEF], true),
        (1, b"Two words", &[1], true),
        // The next cheat takes the place of one without opcodes.
        (2, b"", &[2], true),
        (3, b"[x", &[3], true),
    ];
    assert_eq!(describe(&cheats), expected);
}

#[test]
fn enables_all_cheats_or_only_the_master_cheat() {
    let mut cheats = Box::new(CheatList::new());
    cheats.clear();
    assert!(cheats.parse(b"{Master}00000001[Other]00000002", false));
    let enabled: Vec<_> = cheats.iter().map(CheatEntry::is_enabled).collect();
    assert_eq!(enabled, [true, false]);
}

#[test]
fn refuses_mistakes_in_cheats() {
    let mistakes: [&[u8]; 9] = [
        b"[A]00000001[B",
        b"[A]00000001{B",
        b"[A]00000001[",
        b"[A]00000001 1234567",
        b"[A]00000001 1234567x",
        b"[A]00000001 1234 5678",
        b"[A]00000001 ]",
        b"[A]00000001 {B}00000002{C}",
        b"[A]00000001 +1234567",
    ];
    for text in mistakes {
        let (is_valid, cheats) = parse(text);
        assert!(!is_valid, "{}", text.escape_ascii());
        // The cheats before the mistake stay, but do not run.
        let entry = cheats.iter().find(|entry| entry.cheat_id == 1).unwrap();
        assert_eq!(entry.definition.program(), [1]);
        assert!(!entry.is_enabled());
    }
    assert!(!parse(b"00000001").0, "opcodes need a name");
}

#[test]
fn limits_names_opcodes_and_cheats() {
    let text = |name: usize, opcodes: usize| {
        let mut text = vec![b'['];
        text.resize(name + 1, b'n');
        text.push(b']');
        text.extend(b"0000000F".repeat(opcodes));
        text
    };
    let (is_valid, cheats) = parse(&text(0x3F, 0x100));
    assert!(is_valid);
    assert_eq!(
        cheats.iter().next().unwrap().definition.name(),
        [b'n'; 0x3F]
    );
    let (is_valid, cheats) = parse(&text(0x50, 1));
    assert!(is_valid);
    assert_eq!(
        cheats.iter().next().unwrap().definition.name(),
        [b'n'; 0x3F]
    );
    assert!(!parse(&text(1, 0x101)).0);

    assert!(parse(&b"[A]00000001".repeat(MAX_CHEATS - 1)).0);
    assert!(!parse(&b"[A]00000001".repeat(MAX_CHEATS)).0);
}

#[test]
fn reads_toggles() {
    let toggle = |text: &[u8]| {
        let (_, mut cheats) = parse(b"{A}00000001[A]00000001[B]00000001[C]00000001[C]00000001");
        cheats.entries[2].enabled = 0;
        let is_valid = cheats.parse_toggles(text);
        let enabled = cheats.iter().map(|cheat| cheat.is_enabled().into());
        (is_valid, enabled.collect::<Vec<u8>>())
    };
    assert_eq!(toggle(b""), (true, vec![1, 1, 0, 1, 1]));
    // Of two cheats with the same name, only the first changes.
    let text = b" [A]\nfalse\n[B] TRUE\n[C]oFf\n[Unknown]\n0\n";
    assert_eq!(toggle(text), (true, vec![1, 0, 1, 0, 1]));
    assert_eq!(toggle(b"[A]0 [B]1"), (true, vec![1, 0, 1, 1, 1]));
    assert_eq!(toggle(b"[A]off\n[B]on"), (true, vec![1, 0, 1, 1, 1]));
    // Unknown words change nothing.
    assert_eq!(toggle(b"[A]maybe\n[B]1234567"), (true, vec![1, 1, 0, 1, 1]));
    assert_eq!(toggle(b"[A]0\n[B]"), (true, vec![1, 0, 0, 1, 1]));

    // What comes before a mistake counts.
    let mistakes: [&[u8]; 5] = [
        b"[A]0\n[B]12345678",
        b"[A]0\n[B]\n",
        b"[A]0\n[B",
        b"[A]0\ntrue",
        b"[A]0\n{B}1",
    ];
    for text in mistakes {
        assert_eq!(
            toggle(text),
            (false, vec![1, 0, 0, 1, 1]),
            "{}",
            text.escape_ascii()
        );
    }
}

/// Mounts an SD card for one test at a time.
fn with_sd_card(test: impl FnOnce(&MockFileSystem)) {
    static MOUNT: Mutex<()> = Mutex::new(());
    let _guard = MOUNT.lock().unwrap_or_else(PoisonError::into_inner);
    ams_svc_user::simulation::run(|| {
        ams_fs_client::set_enabled_auto_abort(false);
        let files = MockFileSystem::new();
        ams_fs_client::register("sdmc", Box::new(files.clone()), None).unwrap();
        test(&files);
        ams_fs_client::unregister("sdmc");
    });
}

fn module_id() -> [u8; 0x20] {
    core::array::from_fn(|index| 0xA0 + index as u8)
}

#[test]
fn finds_the_file_of_a_version() {
    with_sd_card(|files| {
        let path = format!("{FOLDER}/a0a1a2a3a4a5a6a7.txt");
        let mut buffer = vec![0; 0x10000];
        let mut cheats = Box::new(CheatList::new());
        let mut load = || {
            let is_valid = cheats.load(PROGRAM, &module_id(), true, &mut buffer);
            (is_valid, cheats.iter().count())
        };
        assert_eq!(load(), (false, 0));
        // The text ends at a zero.
        files.add(&path, b"[A]00000001\0nonsense");
        assert_eq!(load(), (true, 1));
        files.add(&path, b"[A]00000001[B]00000002 nonsense");
        assert_eq!(load(), (false, 2));

        let mut large = b"[A]00000001".to_vec();
        large.resize(0xFFFF, b' ');
        files.add(&path, large.clone());
        assert_eq!(load(), (true, 1));
        large.push(b' ');
        files.add(&path, large);
        assert_eq!(load(), (false, 0));
    });
}

#[test]
fn saves_toggles() {
    with_sd_card(|files| {
        let path = format!("{FOLDER}/toggles.txt");
        let mut buffer = vec![0; 0x10000];
        let (_, mut cheats) = parse(b"{Master}00000001[First]00000002[Second one]00000003");
        assert_eq!(cheats.load_toggles(PROGRAM, &mut buffer), Toggles::Missing);
        // Without the folder, there is no file.
        cheats.save_toggles(PROGRAM);
        assert_eq!(files.get(&path), None);

        files.add(
            &path,
            b"[First]\nfalse\n[Old one]\nfalse\n and a lot of text after it",
        );
        assert_eq!(cheats.load_toggles(PROGRAM, &mut buffer), Toggles::Invalid);
        cheats.save_toggles(PROGRAM);
        let expected = b"[First]\nfalse\n[Second one]\ntrue\n";
        assert_eq!(files.get(&path).unwrap(), expected);

        cheats.get_mut(1).unwrap().enabled = 1;
        assert_eq!(cheats.load_toggles(PROGRAM, &mut buffer), Toggles::Loaded);
        assert!(!cheats.get_mut(1).unwrap().is_enabled());
    });
}
