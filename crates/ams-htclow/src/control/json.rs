// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A small JSON parser that reports what it finds as events.
//!
//! It allocates nothing and does not recurse, because the text comes from outside.

use core::iter;

/// How deep objects and arrays can be nested.
const MAX_DEPTH: u32 = u64::BITS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event<'a> {
    Key(Text<'a>),
    String(Text<'a>),
    /// A number without sign, fraction and exponent that fits. Others are not reported.
    Uint(u32),
    StartObject,
    EndObject,
    StartArray,
    EndArray {
        is_empty: bool,
    },
}

/// A valid string as it is in the text, with its escape sequences.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Text<'a>(&'a [u8]);

impl<'a> Text<'a> {
    /// Returns the bytes up to the first zero. Escaped characters outside of ASCII are 0xFF.
    pub fn bytes(self) -> impl Iterator<Item = u8> + 'a {
        let mut raw = self.0.iter().copied();
        iter::from_fn(move || {
            let byte = raw.next()?;
            if byte != b'\\' {
                return Some(byte);
            }
            Some(match raw.next()? {
                b'b' => 0x08,
                b'f' => 0x0C,
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                b'u' => {
                    let unit = raw.by_ref().take(4).fold(0, |unit, digit| {
                        unit << 4 | (digit as char).to_digit(16).unwrap_or(0)
                    });
                    u8::try_from(unit).ok().filter(u8::is_ascii).unwrap_or(0xFF)
                }
                other => other,
            })
        })
        .take_while(|&byte| byte != 0)
    }

    pub fn is(self, other: &str) -> bool {
        self.bytes().eq(other.bytes())
    }
}

/// The kinds of the open objects and arrays.
#[derive(Default)]
struct Nesting {
    /// The lowest bit is the innermost one, and a one stands for an object.
    kinds: u64,
    depth: u32,
}

impl Nesting {
    fn push(&mut self, is_object: bool) -> Option<()> {
        if self.depth == MAX_DEPTH {
            return None;
        }
        self.kinds = self.kinds << 1 | u64::from(is_object);
        self.depth += 1;
        Some(())
    }

    fn pop(&mut self) {
        self.kinds >>= 1;
        self.depth -= 1;
    }

    /// Returns whether the innermost one is an object, or `None` if nothing is open.
    fn is_object(&self) -> Option<bool> {
        (self.depth > 0).then_some(self.kinds & 1 != 0)
    }
}

struct Reader<'a> {
    text: &'a [u8],
}

impl<'a> Reader<'a> {
    /// Returns the next byte, or zero at the end.
    fn peek(&self) -> u8 {
        self.text.first().copied().unwrap_or(0)
    }

    fn skip(&mut self, count: usize) {
        self.text = &self.text[count..];
    }

    fn skip_whitespace(&mut self) {
        let count = self
            .text
            .iter()
            .take_while(|byte| matches!(byte, b' ' | b'\n' | b'\r' | b'\t'))
            .count();
        self.skip(count);
    }

    fn accept(&mut self, byte: u8) -> bool {
        let is_next = self.text.first() == Some(&byte);
        if is_next {
            self.skip(1);
        }
        is_next
    }

    fn expect(&mut self, expected: &[u8]) -> Option<()> {
        self.text = self.text.strip_prefix(expected)?;
        Some(())
    }

    /// Skips digits and returns how many there were.
    fn skip_digits(&mut self) -> usize {
        let count = self
            .text
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        self.skip(count);
        count
    }

    fn string(&mut self) -> Option<Text<'a>> {
        self.expect(b"\"")?;
        let start = self.text;
        loop {
            match self.peek() {
                b'"' => {
                    let raw = &start[..start.len() - self.text.len()];
                    self.skip(1);
                    return Some(Text(raw));
                }
                b'\\' => {
                    self.skip(1);
                    match self.peek() {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => self.skip(1),
                        b'u' => match self.unicode_escape()? {
                            0xD800..=0xDBFF => {
                                self.expect(b"\\")?;
                                if !matches!(self.unicode_escape()?, 0xDC00..=0xDFFF) {
                                    return None;
                                }
                            }
                            0xDC00..=0xDFFF => return None,
                            _ => {}
                        },
                        _ => return None,
                    }
                }
                0..=0x1F => return None,
                _ => self.skip(1),
            }
        }
    }

    /// Reads the part of an escape sequence behind the backslash.
    fn unicode_escape(&mut self) -> Option<u32> {
        self.expect(b"u")?;
        let digits = self.text.get(..4)?;
        let unit = digits.iter().try_fold(0, |unit, &digit| {
            Some(unit << 4 | (digit as char).to_digit(16)?)
        })?;
        self.skip(4);
        Some(unit)
    }

    /// Reads a number, and returns it if it is one for [`Event::Uint`].
    fn number(&mut self) -> Option<Option<u32>> {
        let start = self.text;
        let is_negative = self.accept(b'-');
        if !self.accept(b'0') && self.skip_digits() == 0 {
            return None;
        }
        let digits = &start[..start.len() - self.text.len()];
        let mut is_integer = !is_negative;
        if self.accept(b'.') {
            is_integer = false;
            if self.skip_digits() == 0 {
                return None;
            }
        }
        if self.accept(b'e') || self.accept(b'E') {
            is_integer = false;
            if !self.accept(b'+') {
                self.accept(b'-');
            }
            if self.skip_digits() == 0 {
                return None;
            }
        }
        Some(
            str::from_utf8(digits)
                .ok()
                .filter(|_| is_integer)
                .and_then(|digits| digits.parse().ok()),
        )
    }
}

/// Calls `on_event` for everything in the text, which can have a comma behind the last entry of an
/// object or an array.
///
/// Returns `None` at the first error. The events before it still count.
pub(super) fn parse(text: &[u8], mut on_event: impl FnMut(Event<'_>)) -> Option<()> {
    let mut reader = Reader { text };
    let mut nesting = Nesting::default();
    reader.skip_whitespace();
    loop {
        match reader.peek() {
            b'{' => {
                reader.skip(1);
                on_event(Event::StartObject);
                nesting.push(true)?;
                reader.skip_whitespace();
                if reader.accept(b'}') {
                    on_event(Event::EndObject);
                    nesting.pop();
                } else {
                    key(&mut reader, &mut on_event)?;
                    continue;
                }
            }
            b'[' => {
                reader.skip(1);
                on_event(Event::StartArray);
                nesting.push(false)?;
                reader.skip_whitespace();
                if reader.accept(b']') {
                    on_event(Event::EndArray { is_empty: true });
                    nesting.pop();
                } else {
                    continue;
                }
            }
            b'"' => on_event(Event::String(reader.string()?)),
            b'n' => reader.expect(b"null")?,
            b't' => reader.expect(b"true")?,
            b'f' => reader.expect(b"false")?,
            _ => {
                if let Some(value) = reader.number()? {
                    on_event(Event::Uint(value));
                }
            }
        }

        // Behind a value there can be the ends of what it is in, and then there is another one.
        loop {
            reader.skip_whitespace();
            let Some(is_object) = nesting.is_object() else {
                return (reader.peek() == 0).then_some(());
            };
            let has_comma = reader.accept(b',');
            if has_comma {
                reader.skip_whitespace();
            }
            if is_object && reader.accept(b'}') {
                on_event(Event::EndObject);
                nesting.pop();
            } else if !is_object && reader.accept(b']') {
                on_event(Event::EndArray { is_empty: false });
                nesting.pop();
            } else if !has_comma {
                return None;
            } else if is_object {
                key(&mut reader, &mut on_event)?;
                break;
            } else {
                break;
            }
        }
    }
}

fn key(reader: &mut Reader<'_>, on_event: &mut impl FnMut(Event<'_>)) -> Option<()> {
    on_event(Event::Key(reader.string()?));
    reader.skip_whitespace();
    reader.expect(b":")?;
    reader.skip_whitespace();
    Some(())
}

#[cfg(test)]
mod tests {
    use std::format;
    use std::string::String;
    use std::vec::Vec;

    use super::*;

    /// Returns the events in a short form, with a `!` at the end after an error.
    fn events(text: &[u8]) -> String {
        let mut out = String::new();
        let text_of = |text: Text<'_>| {
            let bytes: Vec<u8> = text.bytes().collect();
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let result = parse(text, |event| {
            out += &match event {
                Event::Key(key) => format!("{}:", text_of(key)),
                Event::String(string) => format!("'{}'", text_of(string)),
                Event::Uint(value) => format!("#{value}"),
                Event::StartObject => "{".into(),
                Event::EndObject => "}".into(),
                Event::StartArray => "[".into(),
                Event::EndArray { is_empty: true } => "_]".into(),
                Event::EndArray { is_empty: false } => "]".into(),
            };
        });
        if result.is_none() {
            out.push('!');
        }
        out
    }

    #[test]
    fn values() {
        for (text, expected) in [
            ("{}", "{}"),
            (" [ ] ", "[_]"),
            ("[[],{}]", "[[_]{}]"),
            (r#"{"a":1,"b":[2,"x"]}"#, "{a:#1b:[#2'x']}"),
            (
                "{\r\n\t\"a\" : null, \"b\":true,\"c\":false}\r\n",
                "{a:b:c:}",
            ),
            ("4294967295", "#4294967295"),
            ("4294967296", ""),
            ("[-1,-0,1.5,1e3,2E-1,3e+2,0]", "[#0]"),
            // A comma at the end is fine.
            (r#"{"a":[1,],}"#, "{a:[#1]}"),
            // A zero ends the text.
            ("[1]\0garbage", "[#1]"),
            (r#""a\"\\\/\b\f\n\r\tA""#, "'a\"\\/\x08\x0C\n\r\tA'"),
            (r#""\u00e4\ud83d\ude00b""#, "'\u{FFFD}\u{FFFD}\u{FFFD}b'"),
            (r#""a\u0000b""#, "'a'"),
        ] {
            assert_eq!(events(text.as_bytes()), expected, "{text}");
        }
    }

    #[test]
    fn errors_keep_the_events_before_them() {
        for (text, expected) in [
            ("", "!"),
            ("   ", "!"),
            ("{", "{!"),
            ("[", "[!"),
            ("[1", "[#1!"),
            ("[1 2]", "[#1!"),
            ("[,]", "[!"),
            ("{,}", "{!"),
            ("[1,,]", "[#1!"),
            ("[1}", "[#1!"),
            (r#"{"a"}"#, "{a:!"),
            (r#"{"a":}"#, "{a:!"),
            (r#"{a:1}"#, "{!"),
            (r#"{"a":1]"#, "{a:#1!"),
            ("1 1", "#1!"),
            ("01", "#0!"),
            ("-", "!"),
            ("1.", "!"),
            ("1e", "!"),
            ("1e+-1", "!"),
            ("nul", "!"),
            ("\"abc", "!"),
            ("\"a\nb\"", "!"),
            ("\"\\x\"", "!"),
            ("\"\\u12", "!"),
            ("\"\\u12g4\"", "!"),
            ("\"\\ud800\"", "!"),
            ("\"\\ud800\\u0041\"", "!"),
            ("\"\\udc00\"", "!"),
            ("\"\\", "!"),
        ] {
            assert_eq!(events(text.as_bytes()), expected, "{text}");
        }
    }

    #[test]
    fn nesting_has_a_limit() {
        let depth = MAX_DEPTH as usize;
        let deepest = "[".repeat(depth) + &"]".repeat(depth);
        assert!(!events(deepest.as_bytes()).ends_with('!'));
        assert!(events("[".repeat(0x1000).as_bytes()).ends_with('!'));
        assert!(events("{\"a\":".repeat(0x300).as_bytes()).ends_with('!'));
    }

    #[test]
    fn random_text_ends() {
        let mut random = ams_util::TinyMt::from_seed(1);
        let alphabet = b"{}[]\",:\\u0123456789abcdefnrtl \n\0-+.\x80";
        for _ in 0..20_000 {
            let len = random.next_u32() as usize % 40;
            let text: Vec<u8> = (0..len)
                .map(|_| alphabet[random.next_u32() as usize % alphabet.len()])
                .collect();
            let mut count = 0;
            parse(&text, |event| {
                if let Event::Key(text) | Event::String(text) = event {
                    count += text.bytes().count();
                }
            });
            assert!(count <= len);
        }
    }
}
