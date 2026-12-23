// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Reads configuration files.

use crate::{Error, Result};

/// The boot loader ignores what comes after this many bytes of a file.
#[doc(alias = "IniFileSizeMax")]
pub const FILE_SIZE_MAX: usize = 64 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "IniKeyValueEntry")]
pub struct Entry<'a> {
    pub section: &'a [u8],
    pub key: &'a [u8],
    pub value: &'a [u8],
}

impl Entry<'_> {
    /// Returns true if the value starts with a one. Other values, also longer
    /// ones, count by their first character.
    pub fn is_on(&self) -> bool {
        self.value.first() == Some(&b'1')
    }

    /// Reads a hexadecimal number. Other characters count as zeros.
    #[doc(alias = "ParseHexInteger")]
    pub fn hexadecimal(&self) -> u32 {
        let digits = self.value.strip_prefix(b"0x").unwrap_or(self.value);
        digits.iter().fold(0, |number, digit| {
            number << 4 | char::from(*digit).to_digit(16).unwrap_or(0)
        })
    }

    /// Reads a decimal number. Other characters count as zeros.
    #[doc(alias = "ParseDecimalInteger")]
    pub fn decimal(&self) -> u32 {
        self.value.iter().fold(0, |number: u32, digit| {
            let digit = char::from(*digit).to_digit(10).unwrap_or(0);
            number.wrapping_mul(10).wrapping_add(digit)
        })
    }
}

/// The entries of a file in their order. The iterator ends after an error.
#[derive(Clone, Debug)]
#[doc(alias = "ParseIniFile")]
pub struct Entries<'a> {
    rest: &'a [u8],
    section: Option<&'a [u8]>,
}

/// Returns the entries of one section, or an error if any part of the file is
/// damaged.
pub fn section<'a>(
    text: &'a [u8],
    name: &'static str,
) -> Result<impl Iterator<Item = Entry<'a>> + use<'a>> {
    let entries = Entries::new(text);
    if entries.clone().any(|entry| entry.is_err()) {
        return Err(Error::DamagedConfiguration);
    }
    Ok(entries
        .flatten()
        .filter(move |entry| entry.section == name.as_bytes()))
}

impl<'a> Entries<'a> {
    pub fn new(text: &'a [u8]) -> Self {
        Self {
            rest: &text[..text.len().min(FILE_SIZE_MAX)],
            section: None,
        }
    }

    /// Reads one line. `is_last` is set for a line without an end.
    fn line(&mut self, line: &'a [u8], is_last: bool) -> Result<Option<Entry<'a>>> {
        let line = trim_start(line);
        let Some((first, after)) = line.split_first() else {
            return Ok(None);
        };
        match first {
            b';' | b'#' => return Ok(None),
            b'[' => {
                let (name, after) = split_at(after, |byte| byte == b']').ok_or(DAMAGED)?;
                self.section = Some(until_zero(name));
                return is_blank(&after[1..]).then_some(None).ok_or(DAMAGED);
            }
            _ => {}
        }
        let section = self.section.ok_or(DAMAGED)?;
        // The first character is a part of the key, whatever it is.
        let (_, after) =
            split_at(after, |byte| is_blank(&[byte]) || byte == b'=').ok_or(DAMAGED)?;
        let key = &line[..line.len() - after.len()];
        let value = trim_start(after).strip_prefix(b"=").ok_or(DAMAGED)?;
        let value = match split_at(trim_start(value), |byte| byte == b'\r') {
            Some((value, after)) if is_blank(after) => trim_end(value),
            Some(_) => return Err(DAMAGED),
            None if !is_last => trim_end(trim_start(value)),
            None if is_blank(value) => return Err(DAMAGED),
            // Spaces at the end of the file belong to the value.
            None => trim_start(value),
        };
        Ok(Some(Entry {
            section,
            key: until_zero(key),
            value: until_zero(value),
        }))
    }
}

impl<'a> Iterator for Entries<'a> {
    type Item = Result<Entry<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.rest.is_empty() {
            let (line, rest) = match split_at(self.rest, |byte| byte == b'\n') {
                Some((line, rest)) => (line, Some(&rest[1..])),
                None => (self.rest, None),
            };
            self.rest = rest.unwrap_or_default();
            let entry = self.line(line, rest.is_none()).transpose();
            if matches!(entry, Some(Err(_))) {
                self.rest = &[];
            }
            if entry.is_some() {
                return entry;
            }
        }
        None
    }
}

const DAMAGED: Error = Error::DamagedConfiguration;

/// Splits before the first byte that matches.
fn split_at(text: &[u8], matches: impl Fn(u8) -> bool) -> Option<(&[u8], &[u8])> {
    let position = text.iter().position(|byte| matches(*byte))?;
    Some(text.split_at(position))
}

#[doc(alias = "IsWhiteSpace")]
fn is_blank(text: &[u8]) -> bool {
    text.iter().all(|byte| matches!(byte, b' ' | b'\r'))
}

fn trim_start(text: &[u8]) -> &[u8] {
    let blanks = text.iter().take_while(|byte| is_blank(&[**byte])).count();
    &text[blanks..]
}

fn trim_end(text: &[u8]) -> &[u8] {
    let spaces = text.iter().rev().take_while(|byte| **byte == b' ').count();
    &text[..text.len() - spaces]
}

/// Texts end at a zero, also in the middle of a line.
fn until_zero(text: &[u8]) -> &[u8] {
    split_at(text, |byte| byte == 0).map_or(text, |(text, _)| text)
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    fn entry(text: &str) -> Vec<(&[u8], &[u8])> {
        let entries = section(text.as_bytes(), "a").unwrap();
        entries.map(|entry| (entry.key, entry.value)).collect()
    }

    #[test]
    fn reads_the_entries_of_a_section() {
        let text =
            "; note\n[b]\nx=1\n[a] \r\n x  = some text  \r\n#y=2\ny=\nz=3 ;4\n[b]\ny=5\n[a]\nw=6";
        let expected: [(&[u8], &[u8]); 4] = [
            (b"x", b"some text"),
            (b"y", b""),
            (b"z", b"3 ;4"),
            (b"w", b"6"),
        ];
        assert_eq!(entry(text), expected);
        assert_eq!(entry(""), []);
    }

    #[test]
    fn keeps_the_details_of_upstream() {
        // The first character belongs to the key, and only the end of a line
        // cuts spaces off.
        assert_eq!(entry("[a]\n==1"), [(&b"="[..], &b"1"[..])]);
        assert_eq!(entry("[a]\nx=1  "), [(&b"x"[..], &b"1  "[..])]);
        assert_eq!(entry("[a]\nx\0y=1\0 2\n"), [(&b"x"[..], &b"1"[..])]);
        assert_eq!(entry("[a\0b]\n\t=1\n"), [(&b"\t"[..], &b"1"[..])]);
        assert_eq!(entry("[a]\nx=1\r \r"), [(&b"x"[..], &b"1"[..])]);
    }

    #[test]
    fn refuses_damaged_files() {
        for text in [
            "x=1",
            "[a",
            "[a\n]",
            "[a] x\n",
            "[a]\nx\n",
            "[a]\nx y=1\n",
            "[a]\nx",
            "[a]\nx=",
            "[a]\nx=1\r2\n",
            "[b]\nx\n[a]\ny=1\n",
        ] {
            let result = section(text.as_bytes(), "a").map(|_| ());
            assert_eq!(result, Err(Error::DamagedConfiguration), "{text:?}");
        }
    }

    #[test]
    fn only_the_start_of_a_large_file_counts() {
        let mut text = b"[a]\n".to_vec();
        text.resize(FILE_SIZE_MAX, b' ');
        text.extend(b"damaged");
        assert!(section(&text, "a").unwrap().next().is_none());
    }

    #[test]
    fn numbers_have_no_errors() {
        let number = |value: &'static str| Entry {
            section: b"",
            key: b"",
            value: value.as_bytes(),
        };
        assert_eq!(number("0x12aF").hexadecimal(), 0x12AF);
        assert_eq!(number("1g2").hexadecimal(), 0x102);
        assert_eq!(number("0X2").hexadecimal(), 0x002);
        assert_eq!(number("123456789a").hexadecimal(), 0x3456_789A);
        assert_eq!(number("115200").decimal(), 115_200);
        assert_eq!(number("1-2").decimal(), 102);
        assert_eq!(number("4294967297").decimal(), 1);
        assert!(number("12").is_on() && !number("0").is_on() && !number("").is_on());
    }
}
