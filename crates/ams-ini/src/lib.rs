// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Configuration files with sections.
//!
//! ```
//! let text = b"
//! [atmosphere]
//! power_menu_reboot_function = str!payload ; not the default
//! ";
//! ams_ini::parse(text, |entry| {
//!     assert_eq!(entry.section, b"atmosphere");
//!     assert_eq!(entry.name, b"power_menu_reboot_function");
//!     assert_eq!(entry.value, b"str!payload");
//!     true
//! })?;
//! # Ok::<(), ams_ini::Error>(())
//! ```
//!
//! - A name ends with `=` or `:`. White space around names and values does not count.
//! - Lines that begin with `;` or `#` are comments. A `;` after white space begins a comment too.
//! - A line that begins with white space continues the value before it. The handler gets it as
//!   another entry with the same name.
//! - A byte order mark at the start is skipped.
//! - Lines of more than 1151 bytes are split. Of the names of sections, 71 bytes count.
//!
//! The parser needs less than 2 KiB of stack in an optimized build, without what the handler needs.

#![no_std]
#![forbid(unsafe_code)]

use core::convert::Infallible;
use core::fmt;

/// A value in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    /// The section with the entry. It is empty in front of the first section.
    pub section: &'a [u8],
    pub name: &'a [u8],
    pub value: &'a [u8],
}

/// Why a file is not valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E = Infallible> {
    /// The file cannot be read.
    Read(E),
    /// The first line that has an error, or that the handler did not accept. The parser did not
    /// stop there.
    Line(u32),
}

impl<E: fmt::Display> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => error.fmt(f),
            Self::Line(line) => write!(f, "error in line {line}"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> core::error::Error for Error<E> {}

const MAX_LINE_SIZE: usize = 0x47F;

/// Parses text and calls the handler for every entry. The handler returns whether the entry is
/// valid.
#[doc(alias = "ParseString")]
pub fn parse(text: &[u8], handler: impl FnMut(Entry<'_>) -> bool) -> Result<(), Error> {
    let mut left = text;
    parse_from(
        |buffer| {
            let size = left.len().min(buffer.len());
            let (now, later) = left.split_at(size);
            buffer[..size].copy_from_slice(now);
            left = later;
            Ok(size)
        },
        handler,
    )
}

/// Parses text that is read in pieces. `read` fills a buffer with the next bytes and returns their
/// number, which is zero at the end. See [`parse`] for the handler.
#[doc(alias = "ParseFile")]
pub fn parse_from<E>(
    mut read: impl FnMut(&mut [u8]) -> Result<usize, E>,
    handler: impl FnMut(Entry<'_>) -> bool,
) -> Result<(), Error<E>> {
    let mut parser = Parser {
        handler,
        section: Name::EMPTY,
        name: Name::EMPTY,
    };
    let mut buffer = [0; MAX_LINE_SIZE];
    let mut filled = 0;
    let mut is_at_end = false;
    let mut number = 0;
    let mut first_error = None;
    loop {
        while filled < buffer.len() && !is_at_end {
            let size = read(&mut buffer[filled..]).map_err(Error::Read)?;
            filled += size;
            is_at_end = size == 0;
        }
        if filled == 0 {
            return first_error.map_or(Ok(()), |line| Err(Error::Line(line)));
        }

        let line_end = buffer[..filled].iter().position(|byte| *byte == b'\n');
        let size = line_end.map_or(filled, |end| end + 1);
        let mut line = &buffer[..size];
        number += 1;
        if number == 1 {
            line = line.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(line);
        }
        if !parser.line(line) {
            first_error.get_or_insert(number);
        }
        buffer.copy_within(size..filled, 0);
        filled -= size;
    }
}

struct Parser<F> {
    handler: F,
    section: Name,
    /// The last name in the section, for the lines that continue its value.
    name: Name,
}

impl<F: FnMut(Entry<'_>) -> bool> Parser<F> {
    /// Returns whether the line is valid.
    fn line(&mut self, line: &[u8]) -> bool {
        let line = line.split(|byte| *byte == 0).next().unwrap_or_default();
        let is_indented = line.first().is_some_and(is_space);
        let line = trim(line);
        match line {
            [] | [b';' | b'#', ..] => true,
            _ if is_indented && !self.name.get().is_empty() => (self.handler)(Entry {
                section: self.section.get(),
                name: self.name.get(),
                value: line,
            }),
            [b'[', rest @ ..] => match find(rest, b"]") {
                Some(end) => {
                    self.section = Name::new(&rest[..end]);
                    self.name = Name::EMPTY;
                    true
                }
                None => false,
            },
            _ => match find(line, b"=:") {
                Some(end) => {
                    let name = trim(&line[..end]);
                    let value = &line[end + 1..];
                    let value = &value[..comment_start(value).unwrap_or(value.len())];
                    self.name = Name::new(name);
                    (self.handler)(Entry {
                        section: self.section.get(),
                        name,
                        value: trim(value),
                    })
                }
                None => false,
            },
        }
    }
}

/// The start of a name.
struct Name {
    bytes: [u8; Self::MAX_SIZE],
    size: usize,
}

impl Name {
    const MAX_SIZE: usize = 71;
    const EMPTY: Self = Self {
        bytes: [0; Self::MAX_SIZE],
        size: 0,
    };

    fn new(name: &[u8]) -> Self {
        let mut bytes = [0; Self::MAX_SIZE];
        let size = name.len().min(bytes.len());
        bytes[..size].copy_from_slice(&name[..size]);
        Self { bytes, size }
    }

    fn get(&self) -> &[u8] {
        &self.bytes[..self.size]
    }
}

/// Also counts vertical tabs, unlike the function of the standard library.
fn is_space(byte: &u8) -> bool {
    matches!(byte, b' ' | b'\t'..=b'\r')
}

fn trim(text: &[u8]) -> &[u8] {
    let Some(start) = text.iter().position(|byte| !is_space(byte)) else {
        return &[];
    };
    let end = text.iter().rposition(|byte| !is_space(byte));
    &text[start..=end.unwrap_or(start)]
}

/// Returns the position of a comment that does not begin the text.
fn comment_start(text: &[u8]) -> Option<usize> {
    let is_comment = |pair: &[u8; 2]| is_space(&pair[0]) && pair[1] == b';';
    text.array_windows().position(is_comment).map(|at| at + 1)
}

/// Returns the position of the first of the bytes, if it is not in a comment.
fn find(text: &[u8], bytes: &[u8]) -> Option<usize> {
    let end = comment_start(text).unwrap_or(text.len());
    text[..end].iter().position(|byte| bytes.contains(byte))
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::string::String;
    use std::vec::Vec;

    use super::*;

    /// Returns the entries as lines of the form `section/name/value`.
    fn entries(text: &[u8]) -> (String, Result<(), Error>) {
        let mut entries = String::new();
        let result = parse(text, |entry| {
            for text in [entry.section, b"/", entry.name, b"/", entry.value, b"\n"] {
                entries.push_str(str::from_utf8(text).unwrap());
            }
            entry.name != b"bad"
        });
        (entries, result)
    }

    #[test]
    fn finds_entries() {
        let text = b"\xEF\xBB\xBFfirst = 1\r\n\
            [ one ]  ; comment\n\
            # comment\n\
            \x20 ; comment\n\
            \n\
            a=b=c\n\
            key : value;1 ;comment\n\
            empty=\n\
            [two]\n\
            \tindented = yes\n\
            last\t=\x0B 2";
        let expected = "/first/1\n one /a/b=c\n one /key/value;1\n one /empty/\n\
            two/indented/yes\ntwo/last/2\n";
        assert_eq!(entries(text), (expected.into(), Ok(())));
    }

    #[test]
    fn continues_values() {
        let text = b"[s]\nname = one\n  two = 2 ; three\n\n\t[four]\nother = 1\n";
        let expected = "s/name/one\ns/name/two = 2 ; three\ns/name/[four]\ns/other/1\n";
        assert_eq!(entries(text), (expected.into(), Ok(())));
    }

    #[test]
    fn reports_the_first_error_and_goes_on() {
        let (text, result) = entries(b"a=1\nb\n[c\nd=2\n");
        assert_eq!(text, "/a/1\n/d/2\n");
        assert_eq!(result, Err(Error::Line(2)));
        assert_eq!(entries(b"a=1\nbad=2").1, Err(Error::Line(2)));
        assert_eq!(entries(b"[a ;]\n").1, Err(Error::Line(1)));
        assert_eq!(entries(b"").1, Ok(()));
    }

    #[test]
    fn cuts_long_text() {
        let name = "n".repeat(100);
        let (text, result) = entries(std::format!("[{name}]\n{name}=1\n 2\n").as_bytes());
        let short = &name[..71];
        assert_eq!(text, std::format!("{short}/{name}/1\n{short}/{short}/2\n"));
        assert_eq!(result, Ok(()));

        let value = "v".repeat(2 * MAX_LINE_SIZE);
        let (text, result) = entries(std::format!("name={value}\nlast=1").as_bytes());
        let value = &value[..MAX_LINE_SIZE - 5];
        assert_eq!(text, std::format!("/name/{value}\n/last/1\n"));
        assert_eq!(result, Err(Error::Line(2)));
    }

    #[test]
    fn a_zero_byte_ends_the_line() {
        assert_eq!(entries(b"a=1\x002\nb=3").0, "/a/1\n/b/3\n");
    }

    #[test]
    fn reads_in_pieces() {
        let text = b"[section]\nname = value\nother = 1\n".repeat(100);
        let mut left = &text[..];
        let mut names = Vec::new();
        let result = parse_from(
            |buffer| {
                let size = left.len().min(buffer.len()).min(7);
                let piece = left.split_off(..size).unwrap();
                buffer[..size].copy_from_slice(piece);
                Ok::<_, ()>(size)
            },
            |entry| {
                names.push((entry.name.to_vec(), entry.value.to_vec()));
                true
            },
        );
        assert_eq!(result, Ok(()));
        assert_eq!(names.len(), 200);
        assert_eq!(names[199], (b"other".into(), b"1".into()));
        let result = parse_from(|_| Err("no card"), |_| true);
        assert_eq!(result, Err(Error::Read("no card")));
    }
}
