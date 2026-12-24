// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt::{self, Write as _};

/// Largest number of UTF-16 code units in a name.
#[doc(alias = "FF_MAX_LFN")]
pub const MAX_NAME_LEN: usize = 255;

/// The upper half of code page 850.
#[doc(alias = "FF_CODE_PAGE")]
#[rustfmt::skip]
static CODE_PAGE: [u16; 128] = [
    0x00C7, 0x00FC, 0x00E9, 0x00E2, 0x00E4, 0x00E0, 0x00E5, 0x00E7,
    0x00EA, 0x00EB, 0x00E8, 0x00EF, 0x00EE, 0x00EC, 0x00C4, 0x00C5,
    0x00C9, 0x00E6, 0x00C6, 0x00F4, 0x00F6, 0x00F2, 0x00FB, 0x00F9,
    0x00FF, 0x00D6, 0x00DC, 0x00F8, 0x00A3, 0x00D8, 0x00D7, 0x0192,
    0x00E1, 0x00ED, 0x00F3, 0x00FA, 0x00F1, 0x00D1, 0x00AA, 0x00BA,
    0x00BF, 0x00AE, 0x00AC, 0x00BD, 0x00BC, 0x00A1, 0x00AB, 0x00BB,
    0x2591, 0x2592, 0x2593, 0x2502, 0x2524, 0x00C1, 0x00C2, 0x00C0,
    0x00A9, 0x2563, 0x2551, 0x2557, 0x255D, 0x00A2, 0x00A5, 0x2510,
    0x2514, 0x2534, 0x252C, 0x251C, 0x2500, 0x253C, 0x00E3, 0x00C3,
    0x255A, 0x2554, 0x2569, 0x2566, 0x2560, 0x2550, 0x256C, 0x00A4,
    0x00F0, 0x00D0, 0x00CA, 0x00CB, 0x00C8, 0x0131, 0x00CD, 0x00CE,
    0x00CF, 0x2518, 0x250C, 0x2588, 0x2584, 0x00A6, 0x00CC, 0x2580,
    0x00D3, 0x00DF, 0x00D4, 0x00D2, 0x00F5, 0x00D5, 0x00B5, 0x00FE,
    0x00DE, 0x00DA, 0x00DB, 0x00D9, 0x00FD, 0x00DD, 0x00AF, 0x00B4,
    0x00AD, 0x00B1, 0x2017, 0x00BE, 0x00B6, 0x00A7, 0x00F7, 0x00B8,
    0x00B0, 0x00A8, 0x00B7, 0x00B9, 0x00B3, 0x00B2, 0x25A0, 0x00A0,
];

/// Returns the character for a byte of code page 850, which short names use.
///
/// Programs with the original library can use it for paths, too.
#[doc(alias = "ff_oem2uni")]
pub fn code_page_char(byte: u8) -> char {
    match byte.checked_sub(0x80) {
        Some(index) => char::from_u32(CODE_PAGE[usize::from(index)].into())
            .expect("the table has no surrogates"),
        None => byte.into(),
    }
}

/// The name of a file or directory.
#[derive(Clone)]
pub struct Name {
    units: [u16; MAX_NAME_LEN],
    len: u8,
}

impl Name {
    pub(crate) const EMPTY: Self = Self {
        units: [0; MAX_NAME_LEN],
        len: 0,
    };

    /// Takes one part of a path and returns whether it is valid. Dots and spaces
    /// at the end do not count, as on other systems.
    pub(crate) fn set(&mut self, part: &str) -> bool {
        let part = part.trim_end_matches(['.', ' ']);
        let is_invalid = |unit| {
            unit < 0x20
                || matches!(
                    unit,
                    0x22 | 0x2A | 0x2F | 0x3A | 0x3C | 0x3E | 0x3F | 0x5C | 0x7C | 0x7F
                )
        };
        self.len = 0;
        part.encode_utf16()
            .all(|unit| !is_invalid(unit) && self.push(unit))
            && self.len != 0
    }

    /// Removes everything.
    pub(crate) fn clear(&mut self) {
        *self = Self::EMPTY;
    }

    /// Changes a unit of a name that is complete after [`Self::finish`].
    /// Returns whether there is room for it.
    pub(crate) fn set_unit(&mut self, index: usize, unit: u16) -> bool {
        self.units.get_mut(index).map(|slot| *slot = unit).is_some()
    }

    /// Ends the name at the first zero and returns whether anything is left.
    pub(crate) fn finish(&mut self) -> bool {
        let len = self.units.iter().position(|&unit| unit == 0);
        self.len = len.unwrap_or(MAX_NAME_LEN) as u8;
        self.len != 0
    }

    fn push(&mut self, unit: u16) -> bool {
        let slot = self.units.get_mut(usize::from(self.len));
        let has_room = slot.is_some();
        if let Some(slot) = slot {
            *slot = unit;
            self.len += 1;
        }
        has_room
    }

    /// Returns the UTF-16 code units.
    pub fn units(&self) -> &[u16] {
        &self.units[..usize::from(self.len)]
    }

    pub(crate) fn units_mut(&mut self) -> &mut [u16] {
        &mut self.units[..usize::from(self.len)]
    }

    pub fn chars(&self) -> impl Iterator<Item = char> + '_ {
        char::decode_utf16(self.units().iter().copied())
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
    }

    /// Writes the name as UTF-8 to `buffer`, or returns `None` if it does not
    /// fit. Three bytes for each of the [`MAX_NAME_LEN`] units always do.
    pub fn to_str<'a>(&self, buffer: &'a mut [u8]) -> Option<&'a str> {
        let mut len = 0;
        for character in self.chars() {
            let rest = &mut buffer[len..];
            if rest.len() < character.len_utf8() {
                return None;
            }
            len += character.encode_utf8(rest).len();
        }
        core::str::from_utf8(&buffer[..len]).ok()
    }

    /// Compares with a path component without regard to the case of ASCII
    /// letters.
    pub fn eq_ignore_ascii_case(&self, other: &str) -> bool {
        self.chars()
            .map(|character| character.to_ascii_lowercase())
            .eq(other
                .chars()
                .map(|character| character.to_ascii_lowercase()))
    }

    /// Returns the hash that directories of exFAT have, for a name in upper
    /// case.
    pub(crate) fn hash(&self) -> u16 {
        self.units()
            .iter()
            .flat_map(|unit| unit.to_le_bytes())
            .fold(0, rotate_add)
    }
}

impl PartialEq for Name {
    fn eq(&self, other: &Self) -> bool {
        self.units() == other.units()
    }
}

impl Eq for Name {}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.chars()
            .try_for_each(|character| f.write_char(character))
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{self}\"")
    }
}

/// One step of the checksums of exFAT with 16 bits.
pub(crate) const fn rotate_add(sum: u16, byte: u8) -> u16 {
    sum.rotate_right(1).wrapping_add(byte as u16)
}

/// The name in the main entry of FAT directories, with eight bytes for the
/// base and three for the extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShortName {
    pub bytes: [u8; 11],
    /// Which parts are shown in lower case.
    pub case: u8,
}

const LOWER_BASE: u8 = 0x08;
const LOWER_EXTENSION: u8 = 0x10;

/// How well a name fits into a [`ShortName`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fit {
    /// The short name says it all.
    Exact,
    /// Only the case of letters is lost.
    Case,
    /// Characters are lost, so the short name needs a number.
    Lossy,
}

impl ShortName {
    pub fn new(name: &Name) -> (Self, Fit) {
        let units = name.units();
        let start = units
            .iter()
            .position(|&unit| unit != u16::from(b'.') && unit != u16::from(b' '))
            .unwrap_or(0);
        let dot = units
            .iter()
            .rposition(|&unit| unit == u16::from(b'.'))
            .filter(|&dot| dot > start);

        let mut short = Self {
            bytes: [b' '; 11],
            case: 0,
        };
        let (base, extension) = short.bytes.split_at_mut(8);
        let (mut fit, base_case) = fill_part(base, &units[start..dot.unwrap_or(units.len())]);
        let (extension_fit, extension_case) =
            fill_part(extension, dot.map_or(&[], |dot| &units[dot + 1..]));

        if start != 0 || extension_fit == Fit::Lossy {
            fit = Fit::Lossy;
        } else if fit == Fit::Exact {
            fit = extension_fit;
        }
        if fit == Fit::Exact {
            short.case = if base_case { LOWER_BASE } else { 0 }
                | if extension_case { LOWER_EXTENSION } else { 0 };
        }
        (short, fit)
    }

    /// Returns the name with a number at the end of the base. After a few
    /// attempts a part of the hash of the long name makes it different.
    pub fn with_number(mut self, hash: u16, attempt: u32) -> Self {
        const PLAIN_ATTEMPTS: u32 = 4;
        const DIGITS: &[u8; 16] = b"0123456789ABCDEF";

        let used = self.bytes[..8]
            .iter()
            .position(|&byte| byte == b' ')
            .unwrap_or(8);
        let number = if attempt < PLAIN_ATTEMPTS {
            let end = used.min(6);
            self.bytes[end..8].fill(b' ');
            self.bytes[end] = b'~';
            self.bytes[end + 1] = DIGITS[attempt as usize + 1];
            return self;
        } else {
            attempt - PLAIN_ATTEMPTS
        };

        let hash = hash.wrapping_add((number / 9) as u16);
        let end = used.min(2);
        self.bytes[end..8].fill(b' ');
        for (index, byte) in self.bytes[end..][..4].iter_mut().enumerate() {
            *byte = DIGITS[usize::from(hash >> (12 - 4 * index)) & 0xF];
        }
        self.bytes[end + 4] = b'~';
        self.bytes[end + 5] = DIGITS[(number % 9) as usize + 1];
        self
    }

    /// Returns the checksum that connects long names to this one.
    pub fn checksum(&self) -> u8 {
        self.bytes
            .iter()
            .fold(0u8, |sum, &byte| sum.rotate_right(1).wrapping_add(byte))
    }

    /// Stores the name as it is shown.
    pub fn store(self, name: &mut Name) {
        /// Stands for 0xE5 at the start, which would mark a free entry.
        const ESCAPED_E5: u8 = 0x05;

        let mut bytes = self.bytes;
        if bytes[0] == ESCAPED_E5 {
            bytes[0] = 0xE5;
        }

        name.len = 0;
        let mut push_part = |part: &[u8], is_lower: bool| {
            for &byte in part {
                let byte = if is_lower {
                    byte.to_ascii_lowercase()
                } else {
                    byte
                };
                // The table only has characters of one unit.
                name.push(code_page_char(byte) as u16);
            }
        };
        let (base, extension) = bytes.split_at(8);
        push_part(base.trim_ascii_end(), self.case & LOWER_BASE != 0);
        let extension = extension.trim_ascii_end();
        if !extension.is_empty() {
            push_part(b".", false);
            push_part(extension, self.case & LOWER_EXTENSION != 0);
        }
    }
}

/// Converts one part of a name and returns whether it has only lower case.
fn fill_part(bytes: &mut [u8], units: &[u16]) -> (Fit, bool) {
    let mut has_lower = false;
    let mut has_upper = false;
    let mut is_lossy = false;
    let mut len = 0;
    for &unit in units {
        let byte = match u8::try_from(unit) {
            Ok(b' ' | b'.') => {
                is_lossy = true;
                continue;
            }
            Ok(
                byte @ (b'0'..=b'9'
                | b'!'
                | b'#'..=b')'
                | b'-'
                | b'@'
                | b'^'..=b'`'
                | b'{'
                | b'}'
                | b'~'),
            ) => byte,
            Ok(byte @ b'A'..=b'Z') => {
                has_upper = true;
                byte
            }
            Ok(byte @ b'a'..=b'z') => {
                has_lower = true;
                byte.to_ascii_uppercase()
            }
            _ => {
                is_lossy = true;
                b'_'
            }
        };
        let Some(slot) = bytes.get_mut(len) else {
            is_lossy = true;
            break;
        };
        *slot = byte;
        len += 1;
    }

    let fit = if is_lossy {
        Fit::Lossy
    } else if has_lower && has_upper {
        Fit::Case
    } else {
        Fit::Exact
    };
    (fit, has_lower)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::{String, ToString};

    fn parse(part: &str) -> Option<Name> {
        let mut name = Name::EMPTY;
        name.set(part).then_some(name)
    }

    fn stored(short: ShortName) -> std::string::String {
        let mut name = Name::EMPTY;
        short.store(&mut name);
        name.to_string()
    }

    fn short(name: &str) -> (std::string::String, Fit) {
        let (short, fit) = ShortName::new(&parse(name).unwrap());
        let text = std::string::String::from_utf8(short.bytes.to_vec()).unwrap();
        (text, fit)
    }

    #[test]
    fn short_names_follow_the_specification() {
        for (name, bytes, fit) in [
            ("KERNEL.BIN", "KERNEL  BIN", Fit::Exact),
            ("package3", "PACKAGE3   ", Fit::Exact),
            ("ReadMe.txt", "README  TXT", Fit::Case),
            ("exosphere.ini", "EXOSPHERINI", Fit::Lossy),
            (".gitignore", "GITIGNOR   ", Fit::Lossy),
            ("a.b.c", "AB      C  ", Fit::Lossy),
            ("a+b=c", "A_B_C      ", Fit::Lossy),
            ("x y.json", "XY      JSO", Fit::Lossy),
            ("\u{e4}", "_          ", Fit::Lossy),
            ("$%'-_@~`.!()", "$%'-_@~`!()", Fit::Exact),
        ] {
            assert_eq!(short(name), (bytes.to_string(), fit), "{name}");
        }
    }

    #[test]
    fn lower_case_survives_in_the_flags() {
        for name in ["boot.dat", "BOOT.dat", "boot.DAT", "00", "BOOT0"] {
            let (short, fit) = ShortName::new(&parse(name).unwrap());
            assert_eq!(fit, Fit::Exact);
            assert_eq!(stored(short), name);
        }
    }

    #[test]
    fn numbers_make_short_names_different() {
        let (short, _) = ShortName::new(&parse("exosphere.ini").unwrap());
        let mut seen = std::collections::BTreeSet::new();
        for attempt in 0..100 {
            let numbered = short.with_number(0xBEEF, attempt);
            assert!(seen.insert(numbered.bytes));
            assert_eq!(&numbered.bytes[8..], b"INI");
        }
        assert_eq!(&short.with_number(0, 0).bytes, b"EXOSPH~1INI");
        assert_eq!(&short.with_number(0xBEEF, 4).bytes, b"EXBEEF~1INI");
        let (short, _) = ShortName::new(&parse("+").unwrap());
        assert_eq!(&short.with_number(0xBEEF, 0).bytes, b"_~1        ");
        assert_eq!(&short.with_number(0xBEEF, 5).bytes, b"_BEEF~2    ");
    }

    #[test]
    fn code_page_is_used_for_old_names() {
        let short = ShortName {
            bytes: *b"\x05\x84\x99     T  ",
            case: 0,
        };
        assert_eq!(stored(short), "\u{d5}\u{e4}\u{d6}.T");
    }

    #[test]
    fn invalid_names_are_refused() {
        for name in [
            "", ".", "..", " ", "a*b", "a:b", "a?b", "a\"b", "a|b", "<", ">", "a\u{1f}",
        ] {
            assert!(parse(name).is_none(), "{name:?}");
        }
        assert!(parse(&"x".repeat(256)).is_none());
        assert_eq!(parse(&"x".repeat(255)).unwrap().units().len(), 255);
        assert_eq!(parse("a. .").unwrap().to_string(), "a");
    }

    #[test]
    fn names_convert_to_utf8() {
        let name = parse("\u{e4}\u{1f600}x").unwrap();
        assert_eq!(name.units().len(), 4);
        assert_eq!(name.to_str(&mut [0; 7]), Some("\u{e4}\u{1f600}x"));
        assert_eq!(name.to_str(&mut [0; 6]), None);
        assert!(parse("BOOT0").unwrap().eq_ignore_ascii_case("boot0"));
    }

    #[test]
    fn code_page_has_every_byte() {
        let characters: String = [0x00, 0x7F, 0x80, 0x84, 0xE1, 0xFF]
            .map(code_page_char)
            .into_iter()
            .collect();
        assert_eq!(characters, "\0\x7FÇäß\u{A0}");
        assert!((0..=0xFF).all(|byte| code_page_char(byte).len_utf16() == 1));
    }

    #[test]
    fn hash_covers_both_bytes_of_every_unit() {
        let hash = |name| parse(name).unwrap().hash();
        assert_eq!(hash("A"), 0x41u16.rotate_right(1));
        assert_eq!(hash("\u{100}"), 1);
    }
}
