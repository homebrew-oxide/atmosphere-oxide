// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::{Error, ErrorRange, Module, Result, cal, dmnt, fs, powctl, sdmmc, sf, sm, svc};

#[test]
fn encodes_module_and_description() {
    assert_eq!(fs::PATH_NOT_FOUND.raw(), 0x202);
    assert_eq!(svc::INVALID_HANDLE.raw(), 0xE401);
    assert_eq!(sf::hipc::SESSION_CLOSED.raw(), 11 | 301 << 9);
    assert_eq!(svc::INVALID_HANDLE.module(), svc::MODULE);
    assert_eq!(svc::INVALID_HANDLE.description(), 114);
    assert_eq!(Module::new(511).error(8191).raw(), 0x3F_FFFF);
}

#[test]
fn converts_raw_results() {
    assert_eq!(Error::check(0), Ok(()));
    assert_eq!(Error::check(0x202), Err(fs::PATH_NOT_FOUND));
    assert_eq!(Error::raw_result(Ok(())), 0);
    assert_eq!(Error::raw_result(Err(fs::PATH_NOT_FOUND)), 0x202);
}

#[test]
fn reserved_bits_do_not_change_the_code() {
    let error = fs::PATH_NOT_FOUND.with_reserved(0x2A5);
    assert_eq!(error.raw(), 0x202 | 0x2A5 << 22);
    assert_eq!(error.reserved(), 0x2A5);
    assert_ne!(error, fs::PATH_NOT_FOUND);
    assert_eq!(error.code(), fs::PATH_NOT_FOUND);
    assert!(fs::HANDLED_BY_ALL_PROCESS.contains(error));
    assert_eq!(error.with_reserved(0), fs::PATH_NOT_FOUND);
}

#[test]
fn ranges_include_both_ends() {
    let range: ErrorRange = fs::SD_CARD_ACCESS_FAILED.range();
    assert!(range.contains(fs::MODULE.error(2000)));
    assert!(range.contains(fs::MODULE.error(2499)));
    assert!(!range.contains(fs::MODULE.error(1999)));
    assert!(!range.contains(fs::MODULE.error(2500)));
    assert_eq!(Error::from(fs::SD_CARD_ACCESS_FAILED).description(), 2000);
}

#[test]
fn ranges_compare_whole_codes() {
    let range = fs::SD_CARD_ACCESS_FAILED;
    assert!(range.contains(svc::MODULE.error(2100)));
    assert!(!range.contains(svc::MODULE.error(2000)));
    assert!(range.contains(svc::MODULE.error(2499)));
}

#[test]
fn formats_like_the_system() {
    assert_eq!(fs::PATH_NOT_FOUND.to_string(), "2002-0001");
    assert_eq!(sm::mitm::SHOULD_FORWARD_TO_SESSION.to_string(), "2021-1000");
    assert_eq!(
        format!("{:?}", fs::PATH_NOT_FOUND),
        "Error(2002-0001, 0x00000202)"
    );
}

#[test]
fn names_errors() {
    let name = |error: Error| error.name().map(|name| name.to_string());
    assert_eq!(name(fs::PATH_NOT_FOUND).as_deref(), Some("PathNotFound"));
    assert_eq!(
        name(sf::hipc::SESSION_CLOSED).as_deref(),
        Some("SessionClosed")
    );
    assert_eq!(
        name(sf::internal::REQUEST_INVALIDATED_BY_USER).as_deref(),
        Some("RequestInvalidatedByUser")
    );
    assert_eq!(
        name(dmnt::cheat::CHEAT_NOT_ATTACHED).as_deref(),
        Some("CheatNotAttached")
    );
    assert_eq!(
        name(sdmmc::SD_HOST_STANDARD_FAIL_SWITCH_TO_1_8V).as_deref(),
        Some("SdHostStandardFailSwitchTo1_8V")
    );
    assert_eq!(
        name(fs::SD_CARD_ACCESS_FAILED.error()).as_deref(),
        Some("SdCardAccessFailed")
    );
    assert_eq!(name(sf::hipc::MODULE.error(100)), None);
    assert_eq!(name(Module::new(500).error(1)), None);
}

#[test]
fn single_errors_win_over_ranges_in_names() {
    assert_eq!(
        fs::NCA_FILE_SYSTEM_CORRUPTED.error(),
        fs::INVALID_NCA_FILE_SYSTEM_TYPE
    );
    assert_eq!(
        fs::INVALID_NCA_FILE_SYSTEM_TYPE.name().unwrap().constant(),
        "INVALID_NCA_FILE_SYSTEM_TYPE"
    );
}

#[test]
fn shares_errors_between_modules() {
    assert_eq!(
        cal::CALIBRATION_DATA_CRC_ERROR,
        powctl::CALIBRATION_DATA_CRC_ERROR
    );
}

#[test]
fn works_with_the_question_mark_operator() {
    fn fails() -> Result<u32> {
        Error::check(fs::PATH_NOT_FOUND.raw())?;
        Ok(1)
    }
    assert_eq!(fails(), Err(fs::PATH_NOT_FOUND));
}
