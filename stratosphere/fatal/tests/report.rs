// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Compares the reports with those that upstream writes about the same crashes.

mod common;

use std::cell::Cell;

use ams_common::{GIT_REVISION, RELEASE_VERSION};
use ams_fatal_server::{Incident, write_report};
use ams_fs_mock::MockFileSystem;
use ams_sf::TargetFirmware;
use common::*;

const TEXT: &str = "/atmosphere/fatal_reports/01234567890_0100000000001234.log";
const DUMP: &str = "/atmosphere/fatal_reports/dumps/01234567890_0100000000001234.bin";

fn write(files: &MockFileSystem, incident: &Incident) {
    assert!(!incident.report_done.try_wait());
    write_report(files, || 1_234_567_890, incident);
    // The other tasks go on, no matter if there is a report.
    assert!(incident.report_done.try_wait());
}

#[test]
fn reports_have_the_format_of_upstream() {
    run(TargetFirmware::CURRENT, || {
        for (name, golden, stack_size) in [
            ("aarch64", include_str!("golden/aarch64.log"), 0x80),
            ("aarch32", include_str!("golden/aarch32.log"), 0),
        ] {
            let files = MockFileSystem::new();
            let incident = incident(name);
            write(&files, &incident);

            let version = format!("{RELEASE_VERSION}-{GIT_REVISION}");
            let text = String::from_utf8(files.get(TEXT).unwrap()).unwrap();
            assert_eq!(text, golden.replace("{version}", &version));
            let crash = incident.crash;
            let dump = [&crash.tls_dump[..], &crash.stack_dump[..stack_size]].concat();
            assert_eq!(files.get(DUMP).unwrap(), dump);
        }
    });
}

#[test]
fn creport_writes_its_own_report() {
    run(TargetFirmware::CURRENT, || {
        let files = MockFileSystem::new();
        let mut incident = incident("aarch64");
        incident.crash.is_creport = true;
        write(&files, &incident);
        assert_eq!((files.get(TEXT), files.get(DUMP)), (None, None));
    });
}

#[test]
fn keeps_the_files_that_are_there() {
    run(TargetFirmware::CURRENT, || {
        let files = MockFileSystem::new();
        files.add(TEXT, *b"old");
        write(&files, &incident("aarch64"));
        assert_eq!(files.get(TEXT).unwrap(), b"old");
        assert_eq!(files.get(DUMP).unwrap().len(), 0x180);
    });
}

#[test]
fn goes_on_without_an_sd_card() {
    run(TargetFirmware::CURRENT, || {
        let files = MockFileSystem::new();
        files.set_failure(Some(ams_results::fs::SD_CARD_NOT_PRESENT));
        write(&files, &incident("aarch64"));

        // The card is gone when the time is known.
        let files = MockFileSystem::new();
        let incident = incident("aarch64");
        let was_asked = Cell::new(false);
        let timestamp = || {
            was_asked.set(true);
            files.set_failure(Some(ams_results::fs::SD_CARD_NOT_PRESENT));
            0
        };
        write_report(&files, timestamp, &incident);
        assert!(was_asked.get() && incident.report_done.try_wait());
    });
}
