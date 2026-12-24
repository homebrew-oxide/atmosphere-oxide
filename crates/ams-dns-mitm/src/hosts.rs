// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::net::Ipv4Addr;

/// Longer names in a hosts file do not count.
const MAX_NAME_LENGTH: usize = 0x1FF;

/// Host names with other addresses.
///
/// They come from a file where each line has an IPv4 address and then names, with spaces between
/// them. A `*` in a name stands for any text, and a `%` for the
/// [environment](ams_nsd::EnvironmentIdentifier) of Nintendo's servers. Lines that do not start with
/// an address are comments. Later lines replace earlier ones.
///
/// ```
/// use std::net::Ipv4Addr;
///
/// let mut redirections = ams_dns_mitm::Redirections::new();
/// redirections.add_file(b"# Local\n10.0.0.1 *.example.com other-%\n", "lp1");
/// assert_eq!(redirections.find(b"www.example.com"), Some(Ipv4Addr::new(10, 0, 0, 1)));
/// assert_eq!(redirections.find(b"other-lp1"), Some(Ipv4Addr::new(10, 0, 0, 1)));
/// assert_eq!(redirections.find(b"example.com"), None);
/// ```
#[derive(Debug, Default)]
pub struct Redirections {
    /// The newest one is the last one.
    entries: Vec<(Box<[u8]>, Ipv4Addr)>,
}

#[derive(Clone, Copy)]
enum State {
    IgnoredLine,
    BeginLine,
    /// Before the first digit of one of the four numbers.
    BeginNumber(usize),
    Number(usize),
    WhiteSpace,
    HostName,
}

impl Redirections {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Adds the names in a hosts file. The text ends at the first zero.
    #[doc(alias = "ParseHostsFile")]
    pub fn add_file(&mut self, text: &[u8], environment: &str) {
        let mut state = State::BeginLine;
        let mut address = [0; 4];
        let mut number = 0u32;
        let mut name = Vec::new();
        for &byte in text.iter().take_while(|&&byte| byte != 0) {
            let digit = byte.is_ascii_digit().then(|| u32::from(byte - b'0'));
            state = match (state, byte) {
                (State::IgnoredLine | State::BeginLine | State::WhiteSpace, b'\n') => {
                    State::BeginLine
                }
                (State::BeginLine, _) if let Some(digit) = digit => {
                    number = digit;
                    State::Number(0)
                }
                (State::BeginNumber(index), _) if let Some(digit) = digit => {
                    number = digit;
                    State::Number(index)
                }
                (State::Number(index), _) if let Some(digit) = digit => {
                    number = number.wrapping_mul(10).wrapping_add(digit);
                    State::Number(index)
                }
                (State::Number(index @ 0..3), b'.') => {
                    address[index] = number as u8;
                    State::BeginNumber(index + 1)
                }
                (State::Number(3), b' ' | b'\t') => {
                    address[3] = number as u8;
                    State::WhiteSpace
                }
                (State::HostName, b' ' | b'\r' | b'\n' | b'\t') => {
                    self.add(&name, address.into());
                    match byte {
                        b'\n' => State::BeginLine,
                        _ => State::WhiteSpace,
                    }
                }
                (State::WhiteSpace, b' ' | b'\r' | b'\t') => State::WhiteSpace,
                (State::WhiteSpace | State::HostName, _) => {
                    if matches!(state, State::WhiteSpace) {
                        name.clear();
                    }
                    match byte {
                        b'%' => name.extend_from_slice(environment.as_bytes()),
                        _ => name.push(byte),
                    }
                    State::HostName
                }
                // This also ignores the next line if this one ends in the middle of the address.
                _ => State::IgnoredLine,
            };
        }
        if let State::HostName = state {
            self.add(&name, address.into());
        }
    }

    #[doc(alias("AddRedirection", "RemoveRedirection"))]
    fn add(&mut self, name: &[u8], address: Ipv4Addr) {
        if name.len() > MAX_NAME_LENGTH {
            return;
        }
        if let Some(index) = self.entries.iter().position(|(other, _)| **other == *name) {
            self.entries.remove(index);
        }
        self.entries.push((name.into(), address));
    }

    /// Returns the address for a host. If more than one name fits, the newest one counts.
    #[doc(alias = "GetRedirectedHostByName")]
    pub fn find(&self, host: &[u8]) -> Option<Ipv4Addr> {
        let (_, address) = self.iter().find(|(name, _)| matches(name, host))?;
        Some(address)
    }

    /// Returns all names in the order in which they count.
    pub fn iter(&self) -> impl Iterator<Item = (&[u8], Ipv4Addr)> {
        self.entries
            .iter()
            .rev()
            .map(|(name, address)| (&**name, *address))
    }
}

/// Compares a text with a pattern, where `*` stands for any text.
///
/// The text also fits if it ends where the pattern has a `*`, whatever comes after that.
#[doc(alias = "wildcardcmp")]
fn matches(pattern: &[u8], text: &[u8]) -> bool {
    let at = |bytes: &[u8], index: usize| bytes.get(index).copied().unwrap_or(0);
    let (mut p, mut t) = (0, 0);
    // Where the pattern goes on after the last `*`, and where the text starts again if it does not
    // fit.
    let mut retry: Option<(usize, usize)> = None;
    loop {
        let (expected, actual) = (at(pattern, p), at(text, t));
        if actual == 0 {
            if matches!(expected, 0 | b'*') {
                return true;
            }
            match &mut retry {
                Some((start, next)) if at(text, *next) != 0 => {
                    (p, t) = (*start, *next);
                    *next += 1;
                }
                _ => return false,
            }
        } else if expected == actual {
            p += 1;
            t += 1;
        } else if expected == b'*' {
            p += 1;
            retry = Some((p, t));
            if at(pattern, p) == 0 {
                return true;
            }
        } else if retry.is_some() {
            t += 1;
        } else {
            return false;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::format;
    use std::string::{String, ToString};

    use ams_crypto::sha256;

    use super::*;
    use crate::random::Random;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn list(text: &[u8]) -> Vec<String> {
        let mut redirections = Redirections::new();
        redirections.add_file(text, "lp1");
        redirections
            .iter()
            .map(|(host, address)| format!("{} {address}", host.escape_ascii()))
            .collect()
    }

    /// The expected lines come from upstream's code.
    #[test]
    fn reads_files_like_upstream() {
        let text = b"# comment 1.2.3.4 no
127.0.0.1 localhost %.local a-%-b% %
 10.0.0.1 leading.space
10.0.0.2\ttab.example\ttwo.example  three.example
10.0.0.300 overflow.example
4294967297.1.1.1 wrap.example
10.0.0.3
10.0.0
10.0.0.4 after.broken.line
10.0.0.5 next.example
1..2.3 double.dot
1.2.3.4.5 five.numbers
1.2.3.4# comment
10.0.0.6 same.example other.example # words count
10.0.0.7 same.example
10.0.0.8 *.example.*
10.0.0.9 no.newline";
        let expected = [
            "no.newline 10.0.0.9",
            "*.example.* 10.0.0.8",
            "same.example 10.0.0.7",
            "count 10.0.0.6",
            "words 10.0.0.6",
            "# 10.0.0.6",
            "other.example 10.0.0.6",
            "next.example 10.0.0.5",
            "after.broken.line 10.0.0.4",
            "wrap.example 1.1.1.1",
            "overflow.example 10.0.0.44",
            "three.example 10.0.0.2",
            "two.example 10.0.0.2",
            "tab.example 10.0.0.2",
            "lp1 127.0.0.1",
            "a-lp1-blp1 127.0.0.1",
            "lp1.local 127.0.0.1",
            "localhost 127.0.0.1",
        ];
        assert_eq!(list(text), expected);
    }

    #[test]
    fn long_names_do_not_count() {
        let name = "a".repeat(MAX_NAME_LENGTH);
        let text = format!("1.2.3.4 {name} {name}b % c\0 d");
        let expected = ["c", "lp1", &name].map(|name| format!("{name} 1.2.3.4").to_string());
        assert_eq!(list(text.as_bytes()), expected);
    }

    /// The hash comes from upstream's code with the same files.
    #[test]
    fn reads_random_files_like_upstream() {
        const STARTS: [&str; 4] = ["1.2.3.4 ", "10.0.0.1\t", "", "255.256.7.0 b "];
        const ALPHABET: &[u8] = b"01239.. \t\n\n\r%*ax#";
        // Every file goes on with the numbers of the one before.
        let mut random = Random(1);
        let mut all = Vec::new();
        for _ in 0..20_000 {
            let mut text = Vec::new();
            for _ in 0..1 + random.next(4) {
                text.extend(STARTS[random.next(4)].bytes());
                for _ in 0..random.next(12) {
                    text.push(ALPHABET[random.next(ALPHABET.len())]);
                }
                if random.next(3) != 0 {
                    text.push(b'\n');
                }
            }
            let mut redirections = Redirections::new();
            redirections.add_file(&text, "lp1");
            for (host, address) in redirections.iter() {
                all.extend(host);
                all.push(0);
                all.extend(address.octets());
            }
            all.push(1);
        }
        assert_eq!(all.len(), 385_977);
        let expected = "c011282977338b026b6deb8de5c8ac947862ee21421360bd98b9cbae6aa0decc";
        assert_eq!(hex(&sha256(&all)), expected);
    }

    /// All words with up to six letters, the shorter ones first.
    fn words(alphabet: &[u8]) -> Vec<Vec<u8>> {
        let mut words = Vec::from([Vec::new()]);
        let mut index = 0;
        while words[index].len() < 6 {
            for &letter in alphabet {
                words.push([&words[index][..], &[letter]].concat());
            }
            index += 1;
        }
        words
    }

    /// The hash comes from upstream's code with the same words.
    #[test]
    fn compares_wildcards_like_upstream() {
        let texts = words(b"ab");
        let results: Vec<u8> = words(b"ab*")
            .iter()
            .flat_map(|pattern| texts.iter().map(move |text| matches(pattern, text).into()))
            .collect();
        let hits = results.iter().filter(|&&hit| hit == 1).count();
        assert_eq!((hits, results.len()), (38_885, 138_811));
        let expected = "b6d44e78a225da3ae714b8796d1aef2ac83c8dea445cc6318ec0767855ab23c2";
        assert_eq!(hex(&sha256(&results)), expected);
    }
}
