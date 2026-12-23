// SPDX-License-Identifier: GPL-2.0-only

//! Replays a session that was recorded from upstream haze built on the host, with the same files
//! in memory. Every transfer, in order, and the files at the end have to be the same.

mod common;

use ams_haze::{BUFFER_SIZE, Responder, Stop};
use common::{MemoryFs, Usb, pattern, properties};

const SESSION: &str = include_str!("golden/session.txt");

/// A transfer of the computer: bytes, and then as many bytes of the pattern as after the plus.
fn transfer(line: &str) -> Vec<u8> {
    let (hex, length) = line.split_once('+').unwrap_or((line, "0"));
    let mut data: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect();
    data.extend(pattern(length.parse().unwrap()));
    data
}

#[test]
fn matches_upstream_transfer_by_transfer() {
    let mut fs = MemoryFs::default();
    let mut usb = Usb::new(BUFFER_SIZE);
    usb.when_empty = ams_haze::Error::Stop(Stop::Requested);
    let mut expected = String::new();
    let mut files = String::new();
    for line in SESSION.lines() {
        if let Some(path) = line.strip_prefix("dir ") {
            fs.add(path, true, Vec::new());
        } else if let Some(file) = line.strip_prefix("file ") {
            let (path, length) = file.split_once(' ').unwrap();
            fs.add(path, false, pattern(length.parse().unwrap()));
        } else if line.starts_with("= ") {
            files.push_str(line);
            files.push('\n');
        } else {
            if let Some(data) = line.strip_prefix("> ") {
                usb.transfer(transfer(data), data.into());
            }
            expected.push_str(line);
            expected.push('\n');
        }
    }

    let mut device = Responder::new(usb, fs, properties(), 1 << 20);
    assert_eq!(device.run(), Stop::Requested);

    let log = &device.transport().log;
    for (number, (ours, theirs)) in log.lines().zip(expected.lines()).enumerate() {
        assert_eq!(ours, theirs, "transfer {number}");
    }
    assert_eq!(log.lines().count(), expected.lines().count());
    assert_eq!(device.fs().dump(), files);
}
