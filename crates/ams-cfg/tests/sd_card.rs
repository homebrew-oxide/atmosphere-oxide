// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;

use ams_cfg::{OverrideFlags, OverrideStatus};
use ams_ncm_types::ProgramId;
use ams_results::fs;
use ams_sm::{MitmProcessInfo, ServiceName};

use common::{Access, SERVICES};

#[test]
fn the_card_opens_once_when_all_services_are_there() {
    let access = Access::default();
    access.files.add("/atmosphere/flags/one.flag", b"");
    let sd_card = access.sd_card();
    for name in SERVICES {
        assert!(!sd_card.are_required_services_ready());
        assert!(!sd_card.is_initialized());
        assert!(!sd_card.has_global_flag("one"));
        let mut services = access.services.lock().unwrap();
        services.push(ServiceName::new(name));
    }
    assert_eq!(access.opened.load(Ordering::Relaxed), 0);

    assert!(sd_card.has_global_flag("one"));
    assert!(sd_card.is_initialized());
    sd_card.wait_initialized();
    assert_eq!(access.opened.load(Ordering::Relaxed), 1);
    assert!(access.waits.lock().unwrap().is_empty());
}

#[test]
fn waiting_opens_the_card() {
    let access = Access::default();
    let sd_card = access.sd_card();
    sd_card.wait_initialized();
    assert_eq!(
        *access.waits.lock().unwrap(),
        SERVICES.map(ServiceName::new)
    );
    assert!(sd_card.is_initialized());
    assert_eq!(access.opened.load(Ordering::Relaxed), 1);
}

#[test]
fn a_card_that_does_not_open_aborts() {
    let access = Access {
        failure: Some(fs::SD_CARD_NOT_PRESENT),
        ..Access::ready()
    };
    let sd_card = access.sd_card();
    assert!(catch_unwind(AssertUnwindSafe(|| sd_card.is_initialized())).is_err());
}

#[test]
fn flags_are_files_with_a_name() {
    let access = Access::ready();
    access
        .files
        .add("/atmosphere/contents/0100000000001000/flags/own.flag", b"")
        .add("/atmosphere/flags/hbl_homebrew.flag", b"")
        .add("/atmosphere/flags/everything.flag", b"")
        .add("/atmosphere/flags/directory.flag/file", b"");
    let sd_card = access.sd_card();

    let program_id = ProgramId(0x0100_0000_0000_1000);
    assert!(sd_card.has_content_specific_flag(program_id, "own"));
    assert!(!sd_card.has_content_specific_flag(program_id, "homebrew"));
    assert!(!sd_card.has_content_specific_flag(ProgramId(0x1001), "own"));
    assert!(sd_card.has_hbl_flag("homebrew"));
    assert!(sd_card.has_global_flag("hbl_homebrew"));
    assert!(!sd_card.has_global_flag("homebrew"));
    assert!(!sd_card.has_global_flag("directory"));

    let mut process = MitmProcessInfo {
        program_id: program_id.0,
        ..Default::default()
    };
    assert!(sd_card.has_flag(&process, "own"));
    assert!(!sd_card.has_flag(&process, "homebrew"));
    process.override_status = OverrideStatus {
        keys_held: 0,
        flags: OverrideFlags::HBL,
    };
    assert!(sd_card.has_flag(&process, "own"));
    assert!(sd_card.has_flag(&process, "homebrew"));
    assert!(!sd_card.has_flag(&process, "everything"));
}

#[test]
fn global_flags_can_be_deleted() {
    let access = Access::ready();
    access.files.add("/atmosphere/flags/once.flag", b"");
    let sd_card = access.sd_card();
    assert_eq!(sd_card.delete_global_flag("once"), Ok(()));
    assert!(!sd_card.has_global_flag("once"));
    assert_eq!(sd_card.delete_global_flag("once"), Err(fs::PATH_NOT_FOUND));
}
