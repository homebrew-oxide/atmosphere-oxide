// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::borrow::Cow;
use alloc::vec::Vec;

use ams_ini::Entry;
use ams_ncm_types::{ProgramId, SystemAppletId};
use ams_settings::{LanguageCode, RegionCode};
use ams_sm::{OverrideFlags, OverrideStatus};

use crate::OverrideLocale;

/// The bits of the buttons in the state of a controller, with the names for the files.
#[doc(alias = "HidNpadButton")]
const BUTTONS: [(&str, u64); 18] = [
    ("A", 1 << 0),
    ("B", 1 << 1),
    ("X", 1 << 2),
    ("Y", 1 << 3),
    ("LS", 1 << 4),
    ("RS", 1 << 5),
    ("L", BUTTON_L),
    ("R", BUTTON_R),
    ("ZL", 1 << 8),
    ("ZR", 1 << 9),
    ("PLUS", 1 << 10),
    ("MINUS", 1 << 11),
    ("DLEFT", 1 << 12),
    ("DUP", 1 << 13),
    ("DRIGHT", 1 << 14),
    ("DDOWN", 1 << 15),
    ("SL", 1 << 24 | 1 << 26),
    ("SR", 1 << 25 | 1 << 27),
];

const BUTTON_L: u64 = 1 << 6;
const BUTTON_R: u64 = 1 << 7;

/// This is outside of [`OverrideFlags::ADDRESS_SPACE_MASK`], so the loader does not use it.
const ADDRESS_SPACE_64_BIT_42: OverrideFlags =
    OverrideFlags::from_bits_retain(4 << OverrideFlags::ADDRESS_SPACE_SHIFT);

const PROGRAM_COUNT: usize = 8;

/// The longest path of the homebrew loader.
const MAX_HBL_PATH_LENGTH: usize = 0xFE;

/// Whether to override something, depending on the buttons that are down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OverrideKey {
    pub(crate) key_combination: u64,
    /// Override while none of the keys is down instead.
    pub(crate) override_by_default: bool,
}

impl OverrideKey {
    #[doc(alias = "ParseOverrideKey")]
    fn parse(value: &[u8]) -> Self {
        let (name, override_by_default) = match value.strip_prefix(b"!") {
            Some(name) => (name, true),
            None => (value, false),
        };
        let button = BUTTONS
            .iter()
            .find(|(button, _)| name.eq_ignore_ascii_case(button.as_bytes()));
        Self {
            key_combination: button.map_or(0, |&(_, bits)| bits),
            override_by_default,
        }
    }

    #[doc(alias = "IsOverrideMatch")]
    pub(crate) const fn matches(self, keys_held: u64) -> bool {
        self.override_by_default ^ (keys_held & self.key_combination != 0)
    }
}

/// A program that the homebrew loader can replace.
#[derive(Clone, Copy, Debug)]
struct HblProgram {
    program_id: ProgramId,
    key: OverrideKey,
    address_space: OverrideFlags,
}

/// The contents of `override_config.ini`.
#[derive(Debug)]
pub(crate) struct OverrideConfig {
    hbl_programs: [HblProgram; PROGRAM_COUNT],
    any_application: HblProgram,
    is_any_application: bool,
    pub(crate) hbl_path: Cow<'static, [u8]>,
    default_key: OverrideKey,
    default_cheat_key: OverrideKey,
}

impl OverrideConfig {
    /// What counts without the file.
    pub(crate) const fn new() -> Self {
        const OTHER: HblProgram = HblProgram {
            program_id: ProgramId::INVALID,
            key: OverrideKey {
                key_combination: 0,
                override_by_default: false,
            },
            address_space: OverrideFlags::ADDRESS_SPACE_64_BIT_39,
        };
        const ALBUM: HblProgram = HblProgram {
            program_id: ProgramId(SystemAppletId::PHOTO_VIEWER.0),
            key: OverrideKey {
                key_combination: BUTTON_R,
                override_by_default: true,
            },
            ..OTHER
        };
        const NOT_L: OverrideKey = OverrideKey {
            key_combination: BUTTON_L,
            override_by_default: true,
        };
        Self {
            hbl_programs: [ALBUM, OTHER, OTHER, OTHER, OTHER, OTHER, OTHER, OTHER],
            any_application: HblProgram {
                key: OverrideKey {
                    key_combination: BUTTON_R,
                    override_by_default: false,
                },
                ..OTHER
            },
            is_any_application: true,
            hbl_path: Cow::Borrowed(b"/atmosphere/hbl.nsp"),
            default_key: NOT_L,
            default_cheat_key: NOT_L,
        }
    }

    /// Takes over an entry of the file. Returns false if its section is unknown.
    #[doc(alias = "OverrideConfigIniHandler")]
    pub(crate) fn set(&mut self, entry: Entry<'_>) -> bool {
        let Entry { name, value, .. } = entry;
        let is = |other: &str| name.eq_ignore_ascii_case(other.as_bytes());
        if entry.section.eq_ignore_ascii_case(b"hbl_config") {
            if let Some(index) = program_index(name, b"program_id") {
                self.hbl_programs[index].program_id = ProgramId(parse_hex(value));
            } else if let Some(index) = program_index(name, b"override_key") {
                self.hbl_programs[index].key = OverrideKey::parse(value);
            } else if let Some(index) = program_index(name, b"override_address_space") {
                self.hbl_programs[index].address_space = parse_address_space(value);
            } else if is("override_any_app") {
                if value.eq_ignore_ascii_case(b"true") || value == b"1" {
                    self.is_any_application = true;
                } else if value.eq_ignore_ascii_case(b"false") || value == b"0" {
                    self.is_any_application = false;
                }
            } else if is("override_any_app_key") {
                self.any_application.key = OverrideKey::parse(value);
            } else if is("override_any_app_address_space") {
                self.any_application.address_space = parse_address_space(value);
            } else if is("path") {
                self.hbl_path = Cow::Owned(parse_hbl_path(value));
            }
        } else if entry.section.eq_ignore_ascii_case(b"default_config") {
            if is("override_key") {
                self.default_key = OverrideKey::parse(value);
            } else if is("cheat_enable_key") {
                self.default_cheat_key = OverrideKey::parse(value);
            }
        } else {
            return false;
        }
        true
    }

    /// Returns the configuration of a program that has no file of its own.
    pub(crate) const fn content_defaults(&self) -> ContentConfig {
        ContentConfig {
            key: self.default_key,
            cheat_key: self.default_cheat_key,
            locale: OverrideLocale {
                language_code: None,
                region_code: None,
            },
        }
    }

    /// Lets the homebrew loader replace the program if it should.
    pub(crate) fn apply_hbl(&self, status: &mut OverrideStatus, program_id: ProgramId) {
        let programs = self.hbl_programs.iter();
        let is_specific = programs
            .clone()
            .any(|program| program.program_id == program_id);
        let is_any = self.is_any_application && program_id.is_application() && !is_specific;

        let any = is_any.then_some(&self.any_application);
        let specific = programs.filter(|program| program.program_id == program_id);
        for program in any.into_iter().chain(specific) {
            if program.key.matches(status.keys_held) {
                status.flags |= OverrideFlags::HBL;
                status.flags -= OverrideFlags::ADDRESS_SPACE_MASK;
                status.flags |= program.address_space;
            }
        }
    }
}

/// The contents of the `config.ini` of a program.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ContentConfig {
    pub(crate) key: OverrideKey,
    pub(crate) cheat_key: OverrideKey,
    pub(crate) locale: OverrideLocale,
}

impl ContentConfig {
    /// Takes over an entry of the file. Returns false if its section is unknown.
    #[doc(alias = "ContentSpecificIniHandler")]
    pub(crate) fn set(&mut self, entry: Entry<'_>) -> bool {
        const REGIONS: [(&str, RegionCode); 7] = [
            ("jpn", RegionCode::JAPAN),
            ("usa", RegionCode::AMERICA),
            ("eur", RegionCode::EUROPE),
            ("aus", RegionCode::AUSTRALIA),
            ("chn", RegionCode::CHINA),
            ("kor", RegionCode::KOREA),
            ("twn", RegionCode::TAIWAN),
        ];

        if !entry.section.eq_ignore_ascii_case(b"override_config") {
            return false;
        }
        let Entry { name, value, .. } = entry;
        if name.eq_ignore_ascii_case(b"override_key") {
            self.key = OverrideKey::parse(value);
        } else if name.eq_ignore_ascii_case(b"cheat_enable_key") {
            self.cheat_key = OverrideKey::parse(value);
        } else if name.eq_ignore_ascii_case(b"override_language") {
            self.locale.language_code = Some(LanguageCode::from_bytes(value));
        } else if name.eq_ignore_ascii_case(b"override_region") {
            let region = REGIONS
                .iter()
                .find(|(region, _)| value.eq_ignore_ascii_case(region.as_bytes()));
            if let Some(&(_, region)) = region {
                self.locale.region_code = Some(region);
            }
        }
        true
    }
}

/// Returns the index at the end of a name such as `program_id_3`. Without one it is zero.
fn program_index(name: &[u8], prefix: &[u8]) -> Option<usize> {
    let (start, index) = name.split_at_checked(prefix.len())?;
    if !start.eq_ignore_ascii_case(prefix) {
        return None;
    }
    match *index {
        [] => Some(0),
        [b'_', digit @ b'0'..=b'7'] => Some((digit - b'0').into()),
        _ => None,
    }
}

/// Parses the digits at the start of the text.
#[doc(alias = "strtoul")]
fn parse_hex(text: &[u8]) -> u64 {
    let digits = match text {
        [b'0', b'x' | b'X', digits @ ..] => digits,
        _ => text,
    };
    digits
        .iter()
        .map_while(|&digit| char::from(digit).to_digit(16))
        .try_fold(0u64, |value, digit| {
            Some(value.checked_mul(16)? | u64::from(digit))
        })
        .unwrap_or(u64::MAX)
}

/// Parses the size of the address space of homebrew.
///
/// Every unknown text means 32 bits without reserved regions, also `32_no_map` and the like. Upstream
/// forgot a comparison for `32_no_alias`, so that one is not the same. Files can depend on both.
#[doc(alias = "ParseOverrideAddressSpace")]
fn parse_address_space(value: &[u8]) -> OverrideFlags {
    let is_any = |names: &[&str]| {
        names
            .iter()
            .any(|name| value.eq_ignore_ascii_case(name.as_bytes()))
    };
    if is_any(&["39_bit", "39", "32_no_alias"]) {
        OverrideFlags::ADDRESS_SPACE_64_BIT_39
    } else if is_any(&["42_bit", "42"]) {
        ADDRESS_SPACE_64_BIT_42
    } else if is_any(&["36_bit", "36"]) {
        OverrideFlags::ADDRESS_SPACE_64_BIT_36
    } else if is_any(&["32_bit", "32"]) {
        OverrideFlags::empty()
    } else {
        OverrideFlags::ADDRESS_SPACE_32_BIT_NO_RESERVED
    }
}

/// Makes the path start with one slash, and replaces backslashes.
fn parse_hbl_path(value: &[u8]) -> Vec<u8> {
    let start = value.iter().position(|byte| !matches!(byte, b'/' | b'\\'));
    let value = &value[start.unwrap_or(value.len())..];
    let path = core::iter::once(b'/').chain(value.iter().copied());
    path.take(MAX_HBL_PATH_LENGTH)
        .map(|byte| if byte == b'\\' { b'/' } else { byte })
        .collect()
}
