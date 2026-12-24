// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A log of the functions that the program calls, for developers who look for slow accesses.
//!
//! The settings of the console decide where the log goes. The program has to turn it on too, with
//! [`set_local_access_log`].

use alloc::vec::Vec;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use ams_common::RELEASE_VERSION;
use ams_fs::{
    AccessLogMode, BisPartitionId, ContentStorageId, ContentType, DirectoryEntryType,
    GameCardPartition, ImageDirectoryId, MountHostOption, SaveDataSpaceId,
};
use ams_os::{Mutex, expect_success, system_tick, target_firmware, tick_to_time_span};
use ams_results::Result;
use ams_sf::TargetFirmware;
use ams_svc::Tick;
use bitflags::bitflags;

use crate::context::check;
use crate::file_system_proxy;
use crate::priority::{PriorityRaw, current_for_log};

bitflags! {
    /// Which functions are logged.
    #[doc(alias = "AccessLogTarget")]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) struct Target: u32 {
        const APPLICATION = 1 << 0;
        const SYSTEM = 1 << 1;
        const ALL = Self::APPLICATION.bits() | Self::SYSTEM.bits();
    }
}

/// Writes the first line of the log.
#[doc(alias = "AccessLogPrinterCallback")]
pub type StartAccessLogPrinter = fn(&mut dyn Write) -> fmt::Result;

static GLOBAL_MODE: AtomicU32 = AtomicU32::new(AccessLogMode::NONE.0);
static LOCAL_TARGETS: AtomicU32 = AtomicU32::new(0);
static IS_INITIALIZED: AtomicBool = AtomicBool::new(false);
static INITIALIZATION: Mutex<()> = Mutex::new(());
static START_PRINTER: Mutex<Option<StartAccessLogPrinter>> = Mutex::new(None);

/// Returns where the settings of the console send logs.
#[doc(alias = "GetGlobalAccessLogMode")]
pub fn global_access_log_mode() -> Result<AccessLogMode> {
    check(file_system_proxy().global_access_log_mode())
}

pub fn set_global_access_log_mode(mode: AccessLogMode) -> Result {
    check(file_system_proxy().set_global_access_log_mode(mode))
}

fn set_local_targets(targets: Target, is_enabled: bool) {
    match is_enabled {
        true => LOCAL_TARGETS.fetch_or(targets.bits(), Ordering::Relaxed),
        false => LOCAL_TARGETS.fetch_and(!targets.bits(), Ordering::Relaxed),
    };
}

/// Sets whether this program logs the functions for applications.
#[doc(alias = "SetLocalApplicationAccessLog")]
pub fn set_local_access_log(is_enabled: bool) {
    set_local_targets(Target::APPLICATION, is_enabled);
}

/// Sets whether this program logs all functions. Only debug builds do that.
pub fn set_local_system_access_log_for_debug(is_enabled: bool) {
    if cfg!(debug_assertions) {
        set_local_targets(Target::ALL, is_enabled);
    }
}

/// Lets `printer` add a line to the start of the log.
///
/// # Panics
///
/// Panics if there is a printer already.
#[doc(alias = "RegisterStartAccessLogPrinterCallback")]
pub fn register_start_access_log_printer(printer: StartAccessLogPrinter) {
    let previous = START_PRINTER.lock().replace(printer);
    assert!(previous.is_none(), "there already is a printer");
}

/// Text on the heap. Writing fails if there is no memory left.
#[derive(Default)]
pub(crate) struct Text(Vec<u8>);

impl Text {
    pub fn push(&mut self, bytes: &[u8]) -> fmt::Result {
        self.0.try_reserve(bytes.len()).map_err(|_| fmt::Error)?;
        self.0.extend_from_slice(bytes);
        Ok(())
    }

    /// Appends a name and a value in quotes, which can have any bytes.
    pub fn quoted(&mut self, name: &str, value: &[u8]) -> fmt::Result {
        write!(self, ", {name}: \"")?;
        self.push(value)?;
        self.push(b"\"")
    }
}

impl Write for Text {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push(text.as_bytes())
    }
}

/// For functions that have nothing to add to the log.
pub(crate) fn no_details<T>(_text: &mut Text, _value: Option<&T>) -> fmt::Result {
    Ok(())
}

/// A call of a function that may get into the log.
pub(crate) struct Call {
    name: &'static str,
    handle: usize,
    is_enabled: bool,
}

impl Call {
    pub const fn new(name: &'static str, is_enabled: bool) -> Self {
        Self {
            name,
            handle: 0,
            is_enabled,
        }
    }

    pub const fn is_enabled(&self) -> bool {
        self.is_enabled
    }

    /// Adds the address of a file or directory, which tells them apart in the log.
    pub const fn with_handle(mut self, handle: usize) -> Self {
        self.handle = handle;
        self
    }

    /// Calls the function and logs the time that it needed.
    ///
    /// `details` appends to the line and gets the value if there is no error.
    #[doc(alias = "AMS_FS_IMPL_ACCESS_LOG")]
    pub fn run<T>(
        self,
        function: impl FnOnce() -> Result<T>,
        details: impl FnOnce(&mut Text, Option<&T>) -> fmt::Result,
    ) -> Result<T> {
        if !self.is_enabled {
            return function();
        }
        let start = system_tick();
        let result = function();
        self.output(start, &result, details);
        result
    }

    /// Calls the function and logs it only if there is an error.
    #[doc(alias = "AMS_FS_IMPL_ACCESS_LOG_UNLESS_R_SUCCEEDED")]
    pub fn run_and_log_error<T>(
        self,
        function: impl FnOnce() -> Result<T>,
        details: impl FnOnce(&mut Text) -> fmt::Result,
    ) -> Result<T> {
        if !self.is_enabled {
            return function();
        }
        let start = system_tick();
        let result = function();
        if result.is_err() {
            self.output(start, &result, |text, _| details(text));
        }
        result
    }

    #[doc(alias = "OutputAccessLog")]
    pub fn output<T>(
        &self,
        start: Tick,
        result: &Result<T>,
        details: impl FnOnce(&mut Text, Option<&T>) -> fmt::Result,
    ) {
        let end = system_tick();
        let mut text = Text::default();
        let is_complete = self
            .write_line(&mut text, start, end, result, details)
            .is_ok();
        // Without memory there is no log.
        if is_complete {
            output_line(&text.0);
        }
    }

    fn write_line<T>(
        &self,
        text: &mut Text,
        start: Tick,
        end: Tick,
        result: &Result<T>,
        details: impl FnOnce(&mut Text, Option<&T>) -> fmt::Result,
    ) -> fmt::Result {
        write!(
            text,
            "FS_ACCESS {{ start: {:>9}, end: {:>9}, result: 0x{:08X}, handle: 0x",
            tick_to_time_span(start).as_millis(),
            tick_to_time_span(end).as_millis(),
            result.as_ref().err().map_or(0, |error| error.raw()),
        )?;
        match self.handle {
            0 => write!(text, "(nil)")?,
            handle => write!(text, "{handle:#x}")?,
        }
        write!(
            text,
            ", priority: {}, function: \"{}\"",
            priority_name(current_for_log()),
            self.name,
        )?;
        details(text, result.as_ref().ok())?;
        writeln!(text, " }}")
    }
}

const fn priority_name(priority: PriorityRaw) -> &'static str {
    match priority {
        // Upstream has the same name twice.
        PriorityRaw::Realtime | PriorityRaw::Background => "Realtime",
        PriorityRaw::Normal => "Normal",
        PriorityRaw::Low => "Low",
    }
}

fn send(line: &[u8]) {
    // Whoever reads the log sees that a line is missing. The program does not depend on it.
    let _: Result = check(file_system_proxy().output_access_log_to_sd_card(line));
}

/// The console has no other place for logs than the SD card.
fn output_line(line: &[u8]) {
    let mode = GLOBAL_MODE.load(Ordering::Relaxed);
    if mode & AccessLogMode::LOG.0 == 0 && mode & AccessLogMode::SD_CARD.0 != 0 {
        send(line);
    }
}

/// Appends text to the log if it is on the SD card.
pub fn output_access_log_to_only_sd_card(arguments: fmt::Arguments<'_>) {
    if GLOBAL_MODE.load(Ordering::Relaxed) & AccessLogMode::SD_CARD.0 != 0 {
        let mut text = Text::default();
        if text.write_fmt(arguments).is_ok() {
            send(&text.0);
        }
    }
}

#[doc(alias = "GetProgramIndexForAccessLog")]
fn program_index() -> (u32, u32) {
    match target_firmware() >= TargetFirmware::V7_0_0 {
        true => expect_success(file_system_proxy().program_index_for_access_log()),
        false => (0, 0),
    }
}

fn output_start() {
    let (index, count) = program_index();
    let mut text = Text::default();
    let version = RELEASE_VERSION;
    let result = match count < 2 {
        true => writeln!(text, "FS_ACCESS: {{ ams_version: {version}, spec: NX }}"),
        false => writeln!(
            text,
            "FS_ACCESS: {{ ams_version: {version}, spec: NX, program_index: {index} }}"
        ),
    };
    if result.is_ok() {
        output_line(&text.0);
    }
    output_start_of_program();
}

#[doc(alias = "OutputAccessLogStartGeneratedByCallback")]
fn output_start_of_program() {
    let printer = *START_PRINTER.lock();
    if let Some(printer) = printer {
        let mut text = Text::default();
        if printer(&mut text).is_ok() {
            output_line(&text.0);
        }
    }
}

/// Returns whether functions for one of the targets are logged. The first call that could log asks
/// the service.
#[doc(alias = "IsEnabledAccessLog")]
pub(crate) fn is_enabled(targets: Target) -> bool {
    let local = Target::from_bits_retain(LOCAL_TARGETS.load(Ordering::Relaxed));
    if !local.intersects(targets) {
        return false;
    }
    if !IS_INITIALIZED.load(Ordering::Acquire) {
        let _guard = INITIALIZATION.lock();
        if !IS_INITIALIZED.load(Ordering::Relaxed) {
            let mode = expect_success(global_access_log_mode());
            GLOBAL_MODE.store(mode.0, Ordering::Relaxed);
            if mode != AccessLogMode::NONE {
                output_start();
            }
            IS_INITIALIZED.store(true, Ordering::Release);
        }
    }
    GLOBAL_MODE.load(Ordering::Relaxed) != AccessLogMode::NONE.0
}

/// The name of a value in the log, or its number if it has none.
#[doc(alias = "IdString")]
pub(crate) enum IdName {
    Name(&'static str),
    Number(u32),
}

impl fmt::Display for IdName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => f.write_str(name),
            // Upstream prints a signed number.
            Self::Number(number) => write!(f, "{}", number.cast_signed()),
        }
    }
}

macro_rules! id_names {
    ($($type:ident { $($id:ident => $name:literal),+ $(,)? })+) => {$(
        impl From<$type> for IdName {
            fn from(id: $type) -> Self {
                match id {
                    $($type::$id => Self::Name($name),)+
                    id => Self::Number(id.0.into()),
                }
            }
        }
    )+};
}

id_names! {
    ContentStorageId {
        USER => "User",
        SYSTEM => "System",
        SD_CARD => "SdCard",
        SYSTEM_0 => "System0",
    }
    SaveDataSpaceId {
        SYSTEM => "System",
        USER => "User",
        SD_SYSTEM => "SdSystem",
        PROPER_SYSTEM => "ProperSystem",
    }
    ContentType {
        META => "Meta",
        CONTROL => "Control",
        MANUAL => "Manual",
        LOGO => "Logo",
        DATA => "Data",
    }
    BisPartitionId {
        BOOT_PARTITION_1_ROOT => "BootPartition1Root",
        BOOT_PARTITION_2_ROOT => "BootPartition2Root",
        USER_DATA_ROOT => "UserDataRoot",
        BOOT_CONFIG_AND_PACKAGE_2_PART_1 => "BootConfigAndPackage2Part1",
        BOOT_CONFIG_AND_PACKAGE_2_PART_2 => "BootConfigAndPackage2Part2",
        BOOT_CONFIG_AND_PACKAGE_2_PART_3 => "BootConfigAndPackage2Part3",
        BOOT_CONFIG_AND_PACKAGE_2_PART_4 => "BootConfigAndPackage2Part4",
        BOOT_CONFIG_AND_PACKAGE_2_PART_5 => "BootConfigAndPackage2Part5",
        BOOT_CONFIG_AND_PACKAGE_2_PART_6 => "BootConfigAndPackage2Part6",
        CALIBRATION_BINARY => "CalibrationBinary",
        CALIBRATION_FILE => "CalibrationFile",
        SAFE_MODE => "SafeMode",
        USER => "User",
        SYSTEM => "System",
        SYSTEM_PROPER_ENCRYPTION => "SystemProperEncryption",
        SYSTEM_PROPER_PARTITION => "SystemProperPartition",
        DEVICE_TREE_BLOB => "DeviceTreeBlob",
        SYSTEM_0 => "System0",
    }
    DirectoryEntryType {
        DIRECTORY => "Directory",
        FILE => "File",
    }
    GameCardPartition {
        UPDATE => "Update",
        NORMAL => "Normal",
        SECURE => "Secure",
    }
    // Upstream uses this type in the log without names for it.
    ImageDirectoryId {
        NAND => "Nand",
        SD_CARD => "SdCard",
    }
}

impl From<MountHostOption> for IdName {
    fn from(option: MountHostOption) -> Self {
        match option {
            MountHostOption::PSEUDO_CASE_SENSITIVE => {
                Self::Name("MountHostOptionFlag_PseudoCaseSensitive")
            }
            option => Self::Number(option.bits()),
        }
    }
}

/// Appends the result of a function that failed as zero, like upstream.
pub(crate) fn number_or_zero<T: Copy + Default>(value: Option<&T>) -> T {
    value.copied().unwrap_or_default()
}
