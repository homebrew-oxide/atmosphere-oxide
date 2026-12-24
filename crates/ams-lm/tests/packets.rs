// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Writes and reads packets, also damaged ones.
//!
//! The answers in the file come from the C++ code of upstream. Lines that start with `>` are answers
//! to the line before. Bytes are hexadecimal, and `-` stands for none.

use std::fmt::Write;

use ams_diag::Severity;
use ams_lm::{ChunkKey, Packet, PacketFlags, PacketWriter, Packets, TextParser};

/// The thread that wrote the packets in the file.
const THREAD_ID: u64 = 0x1122_3344_5566_7788;

fn hex(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "-".to_owned();
    }
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02x}").unwrap();
        text
    })
}

fn bytes(text: &str) -> Vec<u8> {
    let digits = text.trim_matches('-').as_bytes();
    let byte = |digits: &[u8]| u8::from_str_radix(str::from_utf8(digits).unwrap(), 16).unwrap();
    digits.chunks(2).map(byte).collect()
}

fn write(words: &[&str], answers: &mut Vec<String>) {
    let [
        size,
        severity,
        verbosity,
        process_id,
        is_head,
        is_tail,
        steps @ ..,
    ] = words
    else {
        panic!("{words:?}");
    };
    let severities = [
        Severity::Trace,
        Severity::Info,
        Severity::Warn,
        Severity::Error,
        Severity::Fatal,
    ];
    let mut buffer = vec![0; size.parse().unwrap()];
    let severity = severities[severity.parse::<usize>().unwrap()];
    let mut packet = PacketWriter::new(&mut buffer, severity, verbosity.parse().unwrap(), |data| {
        let mut data = data.to_vec();
        data[8..16].copy_from_slice(&THREAD_ID.to_le_bytes());
        answers.push(hex(&data));
        true
    })
    .with_process_id(process_id.parse().unwrap())
    .with_ends(*is_head == "1", *is_tail == "1");
    for step in steps {
        let (kind, rest) = step.split_once(':').unwrap();
        if kind == "flush" {
            packet.flush(rest == "1");
            continue;
        }
        let (key, data) = rest.split_once(':').unwrap();
        let key = ChunkKey(key.parse().unwrap());
        let data = bytes(data);
        match kind {
            "data" => packet.push(key, &data),
            "text" => packet.push_text(key, str::from_utf8(&data).unwrap()),
            _ => panic!("{step}"),
        }
    }
}

fn parse(data: &[u8], answers: &mut Vec<String>) {
    for packet in Packets::new(data) {
        let header = &packet.header;
        let flag = |flag| u8::from(header.flags.contains(flag));
        answers.push(format!(
            "packet {} {} {} {} {} {} {} {}",
            header.process_id,
            header.thread_id,
            flag(PacketFlags::HEAD),
            flag(PacketFlags::TAIL),
            flag(PacketFlags::LITTLE_ENDIAN),
            header.severity,
            header.verbosity,
            header.payload_size
        ));
        for chunk in packet.chunks() {
            // Upstream only keeps the low half of a key.
            answers.push(format!("chunk {} {}", chunk.key.0 as u32, hex(chunk.data)));
        }
    }
}

#[test]
fn matches_upstream() {
    let mut parser = TextParser::new();
    let mut lines = include_str!("packets.txt").lines().enumerate().peekable();
    while let Some((index, line)) = lines.next() {
        let mut expected = Vec::new();
        while let Some((_, answer)) = lines.next_if(|(_, line)| line.starts_with('>')) {
            expected.push(&answer[2..]);
        }
        let words: Vec<_> = line.split(' ').collect();
        let mut answers = Vec::new();
        match words[..] {
            ["write", ref words @ ..] => write(words, &mut answers),
            ["parse", data] => parse(&bytes(data), &mut answers),
            ["module", data] => {
                let data = bytes(data);
                let name = Packet::from_bytes(&data).unwrap().module_name();
                answers.push(hex(name.unwrap_or_default()));
            }
            ["text", data] => {
                let data = bytes(data);
                let packet = Packet::from_bytes(&data).unwrap();
                parser.parse(&packet, |text| answers.push(hex(text)));
            }
            _ => panic!("{line}"),
        }
        assert_eq!(answers, expected, "line {}: {line}", index + 1);
    }
}

#[test]
fn drops_incomplete_packets() {
    let mut buffer = [0; 0x40];
    let mut data = Vec::new();
    PacketWriter::new(&mut buffer, Severity::Info, 0, |packet| {
        data = packet.to_vec();
        true
    })
    .push_text(ChunkKey::TEXT_LOG, "text");
    assert!(Packet::from_bytes(&data).is_some());
    for size in 0..data.len() {
        assert!(Packet::from_bytes(&data[..size]).is_none());
        assert_eq!(Packets::new(&data[..size]).count(), 0);
    }
    data.push(0);
    assert!(Packet::from_bytes(&data).is_none());
    assert_eq!(Packets::new(&data).count(), 1);

    // No chunk can have a size like this.
    let mut packet = Packet::from_bytes(&data[..data.len() - 1]).unwrap();
    let mut payload = vec![2, 1, b'a', 2];
    payload.extend([0xFF; 8]);
    payload.push(0x7F);
    payload.push(b'b');
    packet.payload = &payload;
    assert_eq!(packet.chunks().count(), 1);
    let mut text = Vec::new();
    TextParser::new().parse(&packet, |part| text.extend_from_slice(part));
    assert_eq!(text, b"ab");
}
