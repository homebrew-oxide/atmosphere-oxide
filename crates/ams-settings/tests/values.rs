// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_settings::{
    FirmwareVersion, Language, LanguageCode, RegionCode, SettingsItemKey, SettingsName,
};
use ams_sf::TargetFirmware;
use bytemuck::Zeroable;

#[test]
fn compares_language_codes_up_to_the_first_zero() {
    assert_eq!(LanguageCode::new("en-US").0, *b"en-US\0\0\0");
    assert_eq!(LanguageCode::new("zh-Hans-and-more").0, *b"zh-Hans-");
    assert_eq!(LanguageCode(*b"ja\0junk!"), Language::Japanese.code());
    assert_ne!(LanguageCode(*b"jajunk!!"), Language::Japanese.code());
    assert_ne!(LanguageCode::default(), Language::Japanese.code());
    assert_eq!(Language::ALL.len(), 18);
}

#[test]
fn knows_the_languages_of_every_version() {
    let count = |version| {
        Language::ALL
            .iter()
            .filter(|language| language.code().is_valid(version))
            .count()
    };
    assert_eq!(count(TargetFirmware::V3_0_2), 15);
    assert_eq!(count(TargetFirmware::V4_0_0), 17);
    assert_eq!(count(TargetFirmware::V10_0_4), 17);
    assert_eq!(count(TargetFirmware::V10_1_0), 18);

    let portuguese = Language::BrazilianPortuguese.code();
    assert!(!portuguese.is_valid(TargetFirmware::V10_0_4));
    assert!(!LanguageCode::new("en").is_valid(TargetFirmware::CURRENT));
}

#[test]
fn checks_regions() {
    assert!(RegionCode::JAPAN.is_valid());
    assert!(RegionCode::TAIWAN.is_valid());
    assert!(!RegionCode(7).is_valid());
    assert!(!RegionCode(-1).is_valid());
}

#[test]
fn compares_only_the_numbers_of_versions() {
    let version = |major, minor, micro| {
        let mut version = FirmwareVersion::zeroed();
        (version.major, version.minor, version.micro) = (major, minor, micro);
        version
    };
    let mut other = version(12, 0, 3);
    other.revision_major = 4;
    other.display_version[..6].copy_from_slice(b"12.0.3");
    assert_eq!(other, version(12, 0, 3));
    assert!(other < version(12, 1, 0));
    assert!(other > version(9, 200, 200));
    assert_eq!(other.target_firmware(), TargetFirmware::V12_0_3);
    assert_eq!(other.display_version(), b"12.0.3");
}

#[test]
fn limits_the_length_of_names() {
    let longest = "n".repeat(SettingsName::MAX_LENGTH);
    let name = SettingsName::from_bytes(longest.as_bytes()).unwrap();
    assert_eq!(name.as_bytes(), longest.as_bytes());
    assert!(SettingsItemKey::from_bytes(&[b'n'; 0x41]).is_none());
    assert_eq!(size_of::<SettingsItemKey>(), 0x48);
}
