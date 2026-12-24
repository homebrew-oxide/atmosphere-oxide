// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod common;

use ams_cfg::{Console, OverrideFlags, OverrideLocale, OverrideStatus, Overrides, SdCard};
use ams_ncm_types::ProgramId;
use ams_results::{Result, fs, sf};
use ams_settings::{Language, RegionCode};

use common::Access;

const MODULE: ProgramId = ProgramId(0x0100_0000_0000_0036);
const HOME_MENU: ProgramId = ProgramId(0x0100_0000_0000_1000);
const ALBUM: ProgramId = ProgramId(0x0100_0000_0000_100D);
const GAME: ProgramId = ProgramId(0x0100_0000_0001_0000);
const OTHER_GAME: ProgramId = ProgramId(0x0100_1520_0002_2000);

const L: u64 = 1 << 6;
const R: u64 = 1 << 7;

const HBL: OverrideFlags = OverrideFlags::HBL;
const SPECIFIC: OverrideFlags = OverrideFlags::PROGRAM_SPECIFIC;
const CHEATS: OverrideFlags = OverrideFlags::CHEAT_ENABLED;
const BITS_39: OverrideFlags = OverrideFlags::ADDRESS_SPACE_64_BIT_39;

const CONFIG: &str = "/atmosphere/config/override_config.ini";

struct State {
    has_home_menu: bool,
    keys_held: Result<u64>,
}

impl Console for State {
    fn has_launched_boot_program(&self, program_id: ProgramId) -> bool {
        assert_eq!(program_id, HOME_MENU);
        self.has_home_menu
    }

    fn keys_held(&self) -> Result<u64> {
        self.keys_held
    }
}

struct Test {
    access: Access,
    sd_card: SdCard<Access>,
    overrides: Overrides,
}

impl Test {
    fn new() -> Self {
        let access = Access::ready();
        Self {
            sd_card: access.sd_card(),
            access,
            overrides: Overrides::new(),
        }
    }

    fn with_config(text: &str) -> Self {
        let test = Self::new();
        test.add(CONFIG, text);
        test
    }

    /// Adds a file without the spaces at the start of lines, which would continue the line before.
    fn add(&self, path: &str, text: &str) {
        let lines: Vec<_> = text.lines().map(str::trim_start).collect();
        self.access.files.add(path, lines.join("\n"));
    }

    fn status(&self, program_id: ProgramId, state: &State) -> OverrideStatus {
        self.overrides.capture(&self.sd_card, state, program_id)
    }

    fn flags(&self, program_id: ProgramId, keys_held: u64) -> OverrideFlags {
        let state = State {
            has_home_menu: true,
            keys_held: Ok(keys_held),
        };
        let status = self.status(program_id, &state);
        let is_early = program_id < HOME_MENU;
        assert_eq!(status.keys_held, if is_early { 0 } else { keys_held });
        status.flags
    }
}

#[test]
fn defaults_count_without_files() {
    let test = Test::new();
    assert_eq!(test.flags(MODULE, R), SPECIFIC);
    assert_eq!(test.flags(HOME_MENU, 0), SPECIFIC | CHEATS);
    assert_eq!(test.flags(HOME_MENU, L), OverrideFlags::empty());
    assert_eq!(test.flags(ALBUM, 0), HBL | BITS_39 | SPECIFIC);
    assert_eq!(test.flags(ALBUM, R), SPECIFIC | CHEATS);
    assert_eq!(test.flags(GAME, 0), SPECIFIC | CHEATS);
    assert_eq!(test.flags(GAME, R), HBL | BITS_39 | SPECIFIC);
    assert_eq!(test.flags(GAME, L | R), HBL | BITS_39);
    assert_eq!(*test.overrides.hbl_path(), *b"/atmosphere/hbl.nsp");
    let locale = test.overrides.locale(&test.sd_card, GAME);
    assert_eq!(locale, OverrideLocale::default());
}

#[test]
fn nothing_is_replaced_without_the_card() {
    let access = Access::default();
    let sd_card = access.sd_card();
    let state = State {
        has_home_menu: true,
        keys_held: Ok(R),
    };
    let status = Overrides::new().capture(&sd_card, &state, MODULE);
    assert_eq!(status, OverrideStatus::default());
}

#[test]
fn programs_before_the_home_menu_are_never_homebrew() {
    let test = Test::new();
    let mut state = State {
        has_home_menu: false,
        keys_held: Ok(R),
    };
    let expected = OverrideStatus {
        keys_held: 0,
        flags: SPECIFIC,
    };
    assert_eq!(test.status(GAME, &state), expected);
    // Buttons that cannot be read replace nothing at all.
    state = State {
        has_home_menu: true,
        keys_held: Err(sf::NOT_SUPPORTED),
    };
    assert_eq!(test.status(GAME, &state), OverrideStatus::default());
}

#[test]
fn the_file_selects_programs_and_buttons() {
    let test = Test::with_config(
        "[hbl_config]
        program_id=0100000000001000
        override_key=!zl
        override_address_space=36_bit
        program_id_3=0100152000022000
        override_key_3=SL
        override_address_space_3=32_bit
        override_any_app_key=PLUS
        override_any_app_address_space=32_no_map
        path=\\homebrew/\\loader.nsp
        [default_config]
        override_key=A
        cheat_enable_key=!B",
    );
    let bits_36 = OverrideFlags::ADDRESS_SPACE_64_BIT_36;
    let no_reserved = OverrideFlags::ADDRESS_SPACE_32_BIT_NO_RESERVED;
    assert_eq!(test.flags(HOME_MENU, 0), HBL | bits_36);
    assert_eq!(test.flags(HOME_MENU, 1 << 8), CHEATS);
    assert_eq!(test.flags(HOME_MENU, 1 << 8 | 1), SPECIFIC | CHEATS);
    assert_eq!(test.flags(ALBUM, 1 << 1), OverrideFlags::empty());
    assert_eq!(test.flags(GAME, 1 << 10), HBL | no_reserved);
    // The entry for one application also wins against the one for all.
    assert_eq!(test.flags(OTHER_GAME, 1 << 10), CHEATS);
    assert_eq!(test.flags(OTHER_GAME, 1 << 24), HBL);
    assert_eq!(test.flags(OTHER_GAME, 1 << 26), HBL);
    assert_eq!(*test.overrides.hbl_path(), *b"/homebrew//loader.nsp");
}

#[test]
fn homebrew_gets_the_address_space_of_the_original() {
    let no_reserved = OverrideFlags::ADDRESS_SPACE_32_BIT_NO_RESERVED;
    let sizes = [
        ("39_BIT", BITS_39),
        ("39", BITS_39),
        ("36", OverrideFlags::ADDRESS_SPACE_64_BIT_36),
        ("32", OverrideFlags::empty()),
        ("42", OverrideFlags::from_bits_retain(4 << 3)),
        ("32_bit_no_alias", no_reserved),
        ("32_no_alias", BITS_39),
        ("39bit", no_reserved),
    ];
    for (text, flags) in sizes {
        let config = format!("[hbl_config]\noverride_any_app_address_space={text}");
        let test = Test::with_config(&config);
        assert_eq!(test.flags(GAME, R), HBL | flags | SPECIFIC, "{text}");
    }
}

#[test]
fn the_file_is_read_again_for_every_program() {
    let test = Test::with_config("[hbl_config]\noverride_any_app=false\npath=a");
    assert_eq!(test.flags(GAME, R), SPECIFIC | CHEATS);
    test.add(CONFIG, "[hbl_config]\noverride_any_app=maybe");
    assert_eq!(test.flags(GAME, R), SPECIFIC | CHEATS);
    assert_eq!(*test.overrides.hbl_path(), *b"/a");
    test.add(CONFIG, "[hbl_config]\noverride_any_app=1");
    assert_eq!(test.flags(GAME, R), HBL | BITS_39 | SPECIFIC);
}

#[test]
fn a_program_can_have_its_own_file() {
    let test = Test::with_config("[default_config]\noverride_key=A\ncheat_enable_key=A");
    test.add(
        "/atmosphere/contents/0100152000022000/config.ini",
        "[override_config]
        override_key=!X
        cheat_enable_key=Y
        override_language=ja
        override_region=EUR
        override_region=somewhere",
    );
    assert_eq!(test.flags(OTHER_GAME, 0), SPECIFIC);
    assert_eq!(test.flags(OTHER_GAME, 1 << 2 | 1 << 3), CHEATS);
    assert_eq!(test.flags(GAME, 1), SPECIFIC | CHEATS);
    assert_eq!(
        test.overrides.locale(&test.sd_card, OTHER_GAME),
        OverrideLocale {
            language_code: Some(Language::Japanese.code()),
            region_code: Some(RegionCode::EUROPE),
        }
    );
}

#[test]
fn damaged_files_count_up_to_the_damage() {
    let long = "p".repeat(1000);
    let texts = [
        "[hbl_config\noverride_any_app=0",
        "\0\u{1}=\n[]\n=\n[hbl_config]\nprogram_id_9=1\nprogram_id_=1\noverride_key_33=A",
        "[hbl_config]\nprogram_id=zz\nprogram_id_1=ffffffffffffffffffff\n[other]\nvalue=1",
    ];
    for text in texts {
        let test = Test::with_config(text);
        assert_eq!(test.flags(GAME, R), HBL | BITS_39 | SPECIFIC, "{text:?}");
    }

    let test = Test::with_config(&format!("[hbl_config]\npath={long}"));
    test.flags(GAME, 0);
    let path = test.overrides.hbl_path();
    assert!(path.starts_with(b"/ppp") && path.len() <= 0xFE);
}

#[test]
fn a_file_that_does_not_open_counts_as_none() {
    struct Failing(Test);

    impl Console for Failing {
        fn has_launched_boot_program(&self, _program_id: ProgramId) -> bool {
            true
        }

        fn keys_held(&self) -> Result<u64> {
            // The file of the program is next.
            self.0.access.files.set_failure(Some(fs::TARGET_LOCKED));
            Ok(0)
        }
    }

    let test = Failing(Test::with_config("[default_config]\noverride_key=A"));
    test.0.add(
        "/atmosphere/contents/0100000000010000/config.ini",
        "[override_config]\noverride_key=!A",
    );
    let status = test.0.overrides.capture(&test.0.sd_card, &test, GAME);
    assert_eq!(status.flags, CHEATS);
}
