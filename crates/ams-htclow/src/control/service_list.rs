// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The list of service channels that both sides send before the connection is ready.
//!
//! It is an object like `{"Chan": ["1:0:0", "4:0:0"], "Prot": 5}`. The parts of a channel are the
//! module, a reserved number and the number of the channel.

use core::fmt;

use super::json::{Event, Text, parse};
use super::state::SERVICE_CHANNELS;
use crate::types::{ChannelKey, ModuleId, PROTOCOL_VERSION};

/// Entries after these are ignored.
const MAX_CHANNELS: usize = 10;

/// What a list from the computer has.
#[derive(Debug, Default)]
pub(super) struct ServiceList {
    channels: [Option<ChannelKey>; MAX_CHANNELS],
    len: usize,
    /// The number of entries, with those that are not valid.
    entry_count: usize,
    pub version: Option<i16>,
}

impl ServiceList {
    pub fn channels(&self) -> impl Iterator<Item = ChannelKey> + Clone {
        self.channels[..self.len].iter().flatten().copied()
    }

    fn add(&mut self, text: Text<'_>) {
        if self.entry_count == MAX_CHANNELS {
            return;
        }
        self.entry_count += 1;
        if let Some(channel) = parse_channel(text.bytes()) {
            self.channels[self.len] = Some(channel);
            self.len += 1;
        }
    }

    /// Reads as much as is valid. The version only counts behind the channels, and the channels
    /// only in front of the version.
    #[doc(alias = "ParseServiceChannel")]
    pub fn parse(text: &[u8]) -> Self {
        #[doc(alias = "JsonHandler")]
        #[derive(Clone, Copy, PartialEq)]
        enum Position {
            Begin,
            Object,
            Channels,
            ChannelArray,
            Version,
            End,
        }

        let mut list = Self::default();
        let mut position = Position::Begin;
        // What comes before an error is used, as if the text ended there.
        let _ = parse(text, |event| match (position, event) {
            (Position::Begin, Event::StartObject) => position = Position::Object,
            (Position::Object, Event::Key(key)) if key.is("Chan") => position = Position::Channels,
            (Position::Object, Event::Key(key)) if key.is("Prot") => position = Position::Version,
            (Position::Channels, Event::StartArray) => position = Position::ChannelArray,
            (Position::ChannelArray, Event::String(text)) => list.add(text),
            (Position::ChannelArray, Event::EndArray { is_empty: false }) => {
                position = Position::Object;
            }
            (Position::Version, Event::Uint(value)) => list.version = Some(value as i16),
            (_, Event::EndObject) => position = Position::End,
            _ => {}
        });
        list
    }
}

/// Reads three numbers with colons in between. The last ones may be missing, as long as there is a
/// module with a colon.
#[doc(alias = "StringToChannel")]
fn parse_channel(text: impl Iterator<Item = u8>) -> Option<ChannelKey> {
    let mut module = None;
    let mut ended_numbers = 0;
    // The current number, or the last one if there was a colon.
    let mut number = 0i64;
    let mut is_in_number = false;
    for byte in text {
        match byte {
            b'0'..=b'9' => {
                if !is_in_number {
                    is_in_number = true;
                    number = 0;
                }
                let digit = i64::from(byte - b'0');
                number = number.saturating_mul(10).saturating_add(digit);
            }
            b':' if is_in_number => {
                match ended_numbers {
                    0 => module = Some(parse_module(number as i32)?),
                    1 => {}
                    _ => return None,
                }
                ended_numbers += 1;
                is_in_number = false;
            }
            // More colons in front of a number do nothing.
            b':' => {}
            _ => return None,
        }
    }
    Some(ChannelKey::new(module?, number as u16))
}

#[doc(alias = "IntegerToModuleId")]
fn parse_module(number: i32) -> Option<ModuleId> {
    let module = ModuleId(u8::try_from(number).ok()?);
    matches!(
        module,
        ModuleId::UNKNOWN | ModuleId::HTCFS | ModuleId::HTCMISC | ModuleId::HTCS
    )
    .then_some(module)
}

/// Writes the channels and the version of this side.
#[doc(alias = "PrintServiceChannels")]
pub(super) fn write_service_list(out: &mut impl fmt::Write) -> fmt::Result {
    out.write_str("{\r\n  \"Chan\" : [\r\n")?;
    for (index, key) in SERVICE_CHANNELS.iter().enumerate() {
        let separator = if index == 0 { "" } else { ",\r\n" };
        let ChannelKey {
            channel,
            reserved,
            module: ModuleId(module),
        } = key;
        write!(out, "{separator} \"{module}:{reserved}:{channel}\"")?;
    }
    write!(out, "\r\n],\r\n  \"Prot\" : {PROTOCOL_VERSION}\r\n}}\r\n")
}

#[cfg(test)]
mod tests {
    use std::string::String;
    use std::vec::Vec;

    use super::*;

    fn channels(text: &str) -> Vec<(u8, u16)> {
        ServiceList::parse(text.as_bytes())
            .channels()
            .map(|key| (key.module.0, key.channel))
            .collect()
    }

    #[test]
    fn reads_what_it_writes() {
        let mut text = String::new();
        write_service_list(&mut text).unwrap();
        assert_eq!(
            text,
            "{\r\n  \"Chan\" : [\r\n \"1:0:0\",\r\n \"3:0:1\",\r\n \"3:0:2\",\r\n \"4:0:0\"\r\n],\r\n  \"Prot\" : 5\r\n}\r\n"
        );
        let list = ServiceList::parse(text.as_bytes());
        assert!(list.channels().eq(SERVICE_CHANNELS));
        assert_eq!(list.version, Some(5));
    }

    #[test]
    fn channel_strings() {
        let parse = |text: &str| {
            parse_channel(text.bytes()).map(|key| (key.module.0, key.reserved, key.channel))
        };
        for (text, expected) in [
            ("1:0:0", Some((1, 0, 0))),
            ("4:9:72", Some((4, 0, 72))),
            ("0:0:65535", Some((0, 0, 65535))),
            ("0:0:65536", Some((0, 0, 0))),
            ("0:0:99999999999999999999", Some((0, 0, 0xFFFF))),
            ("::3:::0:::2", Some((3, 0, 2))),
            ("4294967300:0:1", Some((4, 0, 1))),
            ("3:", Some((3, 0, 3))),
            ("3:7", Some((3, 0, 7))),
            ("3:7:", Some((3, 0, 7))),
            ("", None),
            (":", None),
            ("3", None),
            ("2:0:0", None),
            ("5:0:0", None),
            ("256:0:0", None),
            ("99999999999999999999:0:0", None),
            ("3:0:1:", None),
            ("3:0:1 ", None),
            ("3:0:-1", None),
            ("a:0:0", None),
        ] {
            assert_eq!(parse(text), expected, "{text}");
        }
    }

    #[test]
    fn order_and_errors() {
        // Behind the version nothing else is found.
        let list = ServiceList::parse(br#"{"Prot": 5, "Chan": ["1:0:0"]}"#);
        assert_eq!((list.channels().count(), list.version), (0, Some(5)));
        // The last number wins, also in a list.
        let list = ServiceList::parse(br#"{"Prot": [4, 7, "8", -9]}"#);
        assert_eq!(list.version, Some(7));
        let list = ServiceList::parse(br#"{"Prot": 65540}"#);
        assert_eq!(list.version, Some(4));
        let list = ServiceList::parse(br#"{"Prot": "5"}"#);
        assert_eq!(list.version, None);

        assert_eq!(channels(r#"{"Chan": ["1:0:0", "x", "4:0:0"#), [(1, 0)]);
        assert_eq!(
            channels(r#"{"Chan": ["1:0:0", "x", 7, "4:0:0",],}"#),
            [(1, 0), (4, 0)]
        );
        // An empty list does not end, so strings outside of lists count as well.
        assert_eq!(channels(r#"{"Chan": [], "a": "1:0:0"}"#), [(1, 0)]);
        assert_eq!(
            channels(r#"{"Chan": ["1:0:0"], "Chan": ["1:0:1"]}"#),
            [(1, 0), (1, 1)]
        );
        assert_eq!(channels(r#"{"a": {}, "Chan": ["1:0:0"]}"#), []);
        assert_eq!(channels(r#"[{"Chan": ["1:0:0"]}]"#), [(1, 0)]);
        assert_eq!(channels(r#"{"Chan": "1:0:0"}"#), []);
    }

    #[test]
    fn only_the_first_entries_count() {
        let entries: Vec<String> = (0..40)
            .map(|index| {
                if index == 3 {
                    "\"bad\"".into()
                } else {
                    std::format!("\"4:0:{index}\"")
                }
            })
            .collect();
        let found = channels(&std::format!("{{\"Chan\": [{}]}}", entries.join(",")));
        let expected: Vec<_> = (0..10u16).filter(|index| *index != 3).collect();
        assert_eq!(
            found.iter().map(|entry| entry.1).collect::<Vec<_>>(),
            expected
        );
    }
}
