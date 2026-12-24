// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Settings of the system that the user can change on the SD card.
//!
//! `/atmosphere/config/system_settings.ini` has entries such as `enable_dns_mitm = u8!0x1`. They
//! replace the settings for developers in `set:sys`, which have a name and a key.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;

use ams_diag::log;
use ams_fs::{FileSystem, OpenMode, ReadOption};
use ams_os::Mutex;
use ams_results::{Error, Result, settings};
use ams_settings::{SettingsItemKey, SettingsName, SystemSettings};
use ams_sm::ServiceManager;

use crate::text::parse_number;
use crate::{Console, sd_card};

const MAX_ENTRIES: usize = 0x200;
const MAX_VALUES_SIZE: usize = 0x1_0000;

/// What counts without a file.
#[doc(alias = "LoadDefaultCustomSettings")]
const DEFAULTS: [(&str, &str, &str); 21] = [
    // Error reports do not go to Nintendo.
    ("eupld", "upload_enabled", "u8!0x0"),
    ("ro", "ease_nro_restriction", "u8!0x1"),
    ("lm", "enable_sd_card_logging", "u8!0x1"),
    (
        "lm",
        "sd_card_log_output_directory",
        "str!atmosphere/binlogs",
    ),
    ("erpt", "disable_automatic_report_cleanup", "u8!0x0"),
    // In milliseconds. With zero the screen waits for the user.
    ("atmosphere", "fatal_auto_reboot_interval", "u64!0x0"),
    // `normal`, `rcm` or `payload`.
    ("atmosphere", "power_menu_reboot_function", "str!payload"),
    ("atmosphere", "enable_hbl_bis_write", "u8!0x0"),
    ("atmosphere", "dmnt_cheats_enabled_by_default", "u8!0x1"),
    ("atmosphere", "dmnt_always_save_cheat_toggles", "u8!0x0"),
    ("atmosphere", "fsmitm_redirect_saves_to_sd", "u8!0x0"),
    ("atmosphere", "enable_am_debug_mode", "u8!0x0"),
    ("atmosphere", "enable_dns_mitm", "u8!0x1"),
    ("atmosphere", "add_defaults_to_dns_hosts", "u8!0x1"),
    ("atmosphere", "enable_dns_mitm_debug_log", "u8!0x0"),
    ("atmosphere", "enable_htc", "u8!0x0"),
    ("atmosphere", "enable_standalone_gdbstub", "u8!0x0"),
    ("atmosphere", "enable_log_manager", "u8!0x0"),
    ("atmosphere", "enable_external_bluetooth_db", "u8!0x0"),
    // With zero, an applet gets all the memory but the reservation.
    ("hbloader", "applet_heap_size", "u64!0x0"),
    ("hbloader", "applet_heap_reservation_size", "u64!0x8600000"),
];

/// A name and a key.
type Item = (Box<[u8]>, Box<[u8]>);

struct Store {
    values: BTreeMap<Item, Box<[u8]>>,
    /// The size of all values that were set, even if others replaced them.
    values_size: usize,
}

static STORE: Mutex<Store> = Mutex::new(Store::new());

#[doc(alias = "IsValidSettingsFormat")]
fn has_valid_format(text: &[u8]) -> bool {
    let is_valid = |byte: &u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_');
    !text.ends_with(b".") && text.iter().all(is_valid)
}

#[doc(alias("ValidateSettingsName", "ValidateSettingsItemKey"))]
fn check(name: &[u8], key: &[u8]) -> Result {
    if name.is_empty() {
        return Err(settings::EMPTY_SETTINGS_NAME);
    }
    if name.len() > SettingsName::MAX_LENGTH {
        return Err(settings::TOO_LONG_SETTINGS_NAME);
    }
    if !has_valid_format(name) {
        return Err(settings::INVALID_FORMAT_SETTINGS_NAME);
    }
    if key.is_empty() {
        return Err(settings::EMPTY_SETTINGS_ITEM_KEY);
    }
    if key.len() > SettingsItemKey::MAX_LENGTH {
        return Err(settings::TOO_LONG_SETTINGS_ITEM_KEY);
    }
    if !has_valid_format(key) {
        return Err(settings::INVALID_FORMAT_SETTINGS_ITEM_KEY);
    }
    Ok(())
}

/// Decodes a value like `u8!0x1`. The type can be shortened, so `s!text` is a string too.
#[doc(alias = "ParseSettingsItemValueImpl")]
fn parse_value(value: &[u8]) -> Result<Box<[u8]>> {
    const INVALID: Error = settings::INVALID_FORMAT_SETTINGS_ITEM_VALUE;
    let delimiter = value.iter().position(|&byte| byte == b'!').ok_or(INVALID)?;
    let (kind, text) = (
        value[..delimiter].trim_ascii_start(),
        &value[delimiter + 1..],
    );
    if kind.is_empty() || text.is_empty() {
        return Err(INVALID);
    }

    let is = |name: &str| {
        let start = name.as_bytes().get(..kind.len());
        start.is_some_and(|start| kind.eq_ignore_ascii_case(start))
    };
    let number = parse_number(text, None).to_le_bytes();
    if is("str") || is("string") {
        Ok([text, b"\0"].concat().into())
    } else if is("hex") || is("bytes") {
        if text.len() % 2 != 0 || !text.iter().all(u8::is_ascii_hexdigit) {
            return Err(INVALID);
        }
        Ok(decode_hex(text))
    } else if is("u8") {
        Ok(number[..1].into())
    } else if is("u16") {
        Ok(number[..2].into())
    } else if is("u32") {
        Ok(number[..4].into())
    } else if is("u64") {
        Ok(number.into())
    } else {
        Err(INVALID)
    }
}

/// Decodes bytes in the way that upstream does, which is not what the text says: only the first
/// half of the digits counts, and of each byte only the second digit, as the upper one.
fn decode_hex(text: &[u8]) -> Box<[u8]> {
    let size = text.len() / 2;
    let digit = |index: usize| char::from(text[index]).to_digit(16).unwrap_or(0) as u8;
    let mut bytes = alloc::vec![0; size];
    for index in 0..size {
        bytes[index / 2] = digit(index) << (4 * (index % 2));
    }
    bytes.into()
}

impl Store {
    const fn new() -> Self {
        Self {
            values: BTreeMap::new(),
            values_size: 0,
        }
    }

    #[doc(alias = "ParseSettingsItemValue")]
    fn set(&mut self, name: &[u8], key: &[u8], value: &[u8]) -> Result {
        check(name, key)?;
        let value = parse_value(value)?;
        let values_size = self.values_size + value.len();
        if values_size > MAX_VALUES_SIZE {
            return Err(settings::SETTINGS_ITEM_VALUE_ALLOCATION_FAILED);
        }
        let entry = (name.into(), key.into());
        if self.values.len() == MAX_ENTRIES && !self.values.contains_key(&entry) {
            return Err(settings::SETTINGS_ITEM_VALUE_ALLOCATION_FAILED);
        }
        self.values.insert(entry, value);
        self.values_size = values_size;
        Ok(())
    }

    fn get(&self, name: &[u8], key: &[u8]) -> Result<&[u8]> {
        check(name, key)?;
        let entry = self.values.get(&(name.into(), key.into()));
        entry
            .map(|value| &**value)
            .ok_or(settings::SETTINGS_ITEM_NOT_FOUND)
    }

    fn load_defaults(&mut self, is_usb30_force_enabled: bool) {
        let usb = match is_usb30_force_enabled {
            true => "u8!0x1",
            false => "u8!0x0",
        };
        for (name, key, value) in DEFAULTS
            .into_iter()
            .chain([("usb", "usb30_force_enabled", usb)])
        {
            let result = self.set(name.as_bytes(), key.as_bytes(), value.as_bytes());
            result.expect("the defaults are valid");
        }
    }

    /// Adds the entries of the file. Those with errors do not count.
    #[doc(alias = "LoadSdCardKeyValueStore")]
    fn load(&mut self, file_system: &dyn FileSystem) -> Result {
        let path = sd_card::atmosphere_path("config/system_settings.ini")?;
        // It is fine if there is no file.
        let Ok(file) = file_system.open_file(path.as_path(), OpenMode::READ) else {
            return Ok(());
        };
        let mut offset = 0;
        let read = |buffer: &mut [u8]| {
            let size = file.read(offset, buffer, ReadOption::empty())?;
            offset += size as i64;
            Ok(size)
        };
        let result = ams_ini::parse_from(read, |entry| {
            let result = self.set(entry.section, entry.name, entry.value);
            if let Err(error) = result {
                let (name, key) = (entry.section.escape_ascii(), entry.name.escape_ascii());
                log!("cannot use {name}!{key} in system_settings.ini: {error}");
            }
            result.is_ok()
        });
        match result {
            Err(ams_ini::Error::Read(error)) => Err(error),
            _ => Ok(()),
        }
    }
}

#[doc(alias = "InitializeSdCardKeyValueStore")]
pub(crate) fn initialize(console: &dyn Console, file_system: &dyn FileSystem) {
    let mut store = Store::new();
    store.load_defaults(console.is_usb30_force_enabled());
    if let Err(error) = store.load(file_system) {
        log!("cannot read system_settings.ini: {error}");
    }
    *STORE.lock() = store;
}

/// Returns the size of a setting that is on the SD card or has a default.
#[doc(alias = "GetSdCardKeyValueStoreSettingsItemValueSize")]
pub fn sd_card_item_size(name: &[u8], key: &[u8]) -> Result<usize> {
    STORE.lock().get(name, key).map(<[u8]>::len)
}

/// Copies a setting that is on the SD card or has a default, or the start of it. Returns the number
/// of bytes.
#[doc(alias = "GetSdCardKeyValueStoreSettingsItemValue")]
pub fn read_sd_card_item(name: &[u8], key: &[u8], buffer: &mut [u8]) -> Result<usize> {
    let store = STORE.lock();
    let value = store.get(name, key)?;
    let size = value.len().min(buffer.len());
    buffer[..size].copy_from_slice(&value[..size]);
    Ok(size)
}

/// Copies a setting from the SD card, or else from the system.
#[doc(alias = "settings::fwdbg::GetSettingsItemValue")]
pub fn read_item(name: &[u8], key: &[u8], buffer: &mut [u8]) -> Result<usize> {
    if let Ok(size) = read_sd_card_item(name, key, buffer) {
        return Ok(size);
    }
    let name = SettingsName::from_bytes(name).ok_or(settings::TOO_LONG_SETTINGS_NAME)?;
    let key = SettingsItemKey::from_bytes(key).ok_or(settings::TOO_LONG_SETTINGS_ITEM_KEY)?;
    SystemSettings::open(&ServiceManager::open()?)?.read_item(&name, &key, buffer)
}

/// Returns whether a setting with the name `atmosphere` is switched on.
pub fn is_enabled(key: &str) -> bool {
    let mut value = [0];
    read_item(b"atmosphere", key.as_bytes(), &mut value) == Ok(1) && value != [0]
}

#[cfg(test)]
mod tests {
    use ams_fs_mock::MockFileSystem;

    use super::*;

    const INVALID: Result<&[u8]> = Err(settings::INVALID_FORMAT_SETTINGS_ITEM_VALUE);

    /// The expected values come from upstream's code.
    #[test]
    fn decodes_values_like_upstream() {
        let cases: [(&[u8], Result<&[u8]>); 24] = [
            (b"u8!0x1", Ok(&[1])),
            (b"u8!0x1FF", Ok(&[255])),
            (b"u16!010", Ok(&[8, 0])),
            (b"u32!-1", Ok(&[255; 4])),
            (b"u64!18446744073709551616", Ok(&[255; 8])),
            (b"u!7", Ok(&[7])),
            (b"U1!513", Ok(&[1, 2])),
            (b"s!text", Ok(b"text\0")),
            (b"STRING! a b ", Ok(b" a b \0")),
            (b"strings!x", INVALID),
            (b"str !x", INVALID),
            (b" \tstr!x", Ok(b"x\0")),
            (b"h!0123456789", Ok(&[16, 48, 4, 0, 0])),
            (b"hex!0102", Ok(&[16, 0])),
            (b"bytes!aB", Ok(&[10])),
            (b"hex!123", INVALID),
            (b"hex!1g", INVALID),
            (b"u8!", INVALID),
            (b"!1", INVALID),
            (b"u8", INVALID),
            (b"x!1", INVALID),
            (b"u8!text", Ok(&[0])),
            (b"str!a!b", Ok(b"a!b\0")),
            (b" !1", INVALID),
        ];
        for (text, value) in cases {
            let actual = parse_value(text);
            assert_eq!(
                actual.as_deref(),
                value.as_ref().copied(),
                "{}",
                text.escape_ascii()
            );
        }
    }

    /// The expected values come from upstream's code.
    #[test]
    fn checks_names_and_keys() {
        let (long, too_long) = ([b'a'; 0x40], [b'a'; 0x41]);
        let cases: [(&[u8], &[u8], Result); 12] = [
            (b"", b"a", Err(settings::EMPTY_SETTINGS_NAME)),
            (b"a", b"", Err(settings::EMPTY_SETTINGS_ITEM_KEY)),
            (b"A", b"a", Err(settings::INVALID_FORMAT_SETTINGS_NAME)),
            (b"a", b"A", Err(settings::INVALID_FORMAT_SETTINGS_ITEM_KEY)),
            (b"a.", b"a", Err(settings::INVALID_FORMAT_SETTINGS_NAME)),
            (b"a", b"a.", Err(settings::INVALID_FORMAT_SETTINGS_ITEM_KEY)),
            (b".a-_0", b"a", Ok(())),
            (&long, b"a", Ok(())),
            (&too_long, b"a", Err(settings::TOO_LONG_SETTINGS_NAME)),
            (b"a", &too_long, Err(settings::TOO_LONG_SETTINGS_ITEM_KEY)),
            (b"a b", b"", Err(settings::INVALID_FORMAT_SETTINGS_NAME)),
            (&long, &long, Ok(())),
        ];
        for (name, key, result) in cases {
            assert_eq!(check(name, key), result, "{}", name.escape_ascii());
        }
    }

    #[test]
    fn the_file_replaces_the_defaults_and_mistakes_do_not_count() {
        let file_system = MockFileSystem::new();
        let text = b"
            [atmosphere]
            enable_dns_mitm = u8!0x0
            Wrong = u8!0x1
            enable_htc = x
            [eupld]
            upload_enabled = u8!0x1
            [own]
            text = str!some text
        ";
        let lines: Vec<_> = text
            .split(|&byte| byte == b'\n')
            .map(<[u8]>::trim_ascii)
            .collect();
        file_system.add(
            "/atmosphere/config/system_settings.ini",
            lines.join(&b"\n"[..]),
        );
        let mut store = Store::new();
        store.load_defaults(true);
        assert_eq!(store.values.len(), 22);
        store.load(&file_system).unwrap();
        assert_eq!(store.get(b"atmosphere", b"enable_dns_mitm"), Ok(&[0][..]));
        assert_eq!(store.get(b"atmosphere", b"enable_htc"), Ok(&[0][..]));
        assert_eq!(store.get(b"eupld", b"upload_enabled"), Ok(&[1][..]));
        assert_eq!(store.get(b"usb", b"usb30_force_enabled"), Ok(&[1][..]));
        assert_eq!(store.get(b"own", b"text"), Ok(&b"some text\0"[..]));
        assert_eq!(
            store.get(b"own", b"other"),
            Err(settings::SETTINGS_ITEM_NOT_FOUND)
        );
        assert_eq!(store.values.len(), 23);
    }

    #[test]
    fn space_for_settings_is_limited() {
        const FULL: Result = Err(settings::SETTINGS_ITEM_VALUE_ALLOCATION_FAILED);
        let mut store = Store::new();
        for index in 0..MAX_ENTRIES {
            let key = alloc::format!("k{index}");
            store.set(b"a", key.as_bytes(), b"u8!1").unwrap();
        }
        assert_eq!(store.set(b"a", b"another", b"u8!1"), FULL);
        store.set(b"a", b"k0", b"u8!2").unwrap();

        // Values that were replaced still count.
        let mut store = Store::new();
        let value = [&b"str!"[..], &[b'x'; 0x7FFF]].concat();
        store.set(b"a", b"a", &value).unwrap();
        store.set(b"a", b"a", &value).unwrap();
        assert_eq!(store.set(b"a", b"b", b"u8!1"), FULL);
        assert_eq!(
            store.get(b"a", b"b"),
            Err(settings::SETTINGS_ITEM_NOT_FOUND)
        );
    }
}
