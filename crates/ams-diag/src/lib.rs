// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Logs.
//!
//! [`log!`] prints a line to the debug output of the kernel. A program can send the lines to
//! another place with [`set_log_observer`].
//!
//! ```
//! let count = 3;
//! ams_diag::log!("loaded {count} programs");
//! ams_diag::log!(module: "loader", severity: Warn, "{count} programs are missing");
//! ```
//!
//! Only builds with debug assertions or with the feature `log` have logs. In other builds the
//! macro does nothing, and does not evaluate its arguments.
//!
//! A line needs 256 bytes of stack for its text. Longer text is cut off.

#![no_std]
#![forbid(unsafe_code)]

mod print;

use core::fmt;

use ams_os::Mutex;
use ams_util::BufferWriter;

pub use print::print_record;

/// Whether this build has logs.
pub const ENABLED: bool = cfg!(any(debug_assertions, feature = "log"));

/// How important a line is.
#[doc(alias = "LogSeverity")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Severity {
    Trace = 0,
    Info = 1,
    Warn = 2,
    Error = 3,
    Fatal = 4,
}

/// A line of the log.
#[doc(alias("LogMetaData", "LogBody", "SourceInfo"))]
#[derive(Clone, Copy, Debug)]
pub struct Record<'a> {
    pub severity: Severity,
    pub verbosity: u8,
    /// The part of the program that the line is about. It is empty for most lines.
    pub module: &'a str,
    /// The file with the call of the macro.
    pub file: &'static str,
    /// The line of the call in the file.
    pub line: u32,
    /// The path of the Rust module with the call.
    pub path: &'static str,
    /// The text, without the end of the line.
    pub message: &'a str,
}

/// Prints a line.
///
/// The arguments are the same as for `format!`. `module` and `severity` can be in front of them, and
/// `verbosity` between these two and the text. The line ends by itself.
#[doc(alias(
    "AMS_LOG",
    "AMS_VLOG",
    "AMS_PUT",
    "AMS_SDK_LOG",
    "AMS_STRUCTURED_LOG",
    "AMS_STRUCTURED_VLOG",
    "AMS_STRUCTURED_PUT"
))]
#[macro_export]
macro_rules! log {
    (module: $module:expr, severity: $severity:ident, verbosity: $verbosity:expr, $($text:tt)+) => {
        if $crate::ENABLED {
            $crate::write(
                &$crate::Record {
                    severity: $crate::Severity::$severity,
                    verbosity: $verbosity,
                    module: $module,
                    file: ::core::file!(),
                    line: ::core::line!(),
                    path: ::core::module_path!(),
                    message: "",
                },
                ::core::format_args!($($text)+),
            );
        }
    };
    (module: $module:expr, severity: $severity:ident, $($text:tt)+) => {
        $crate::log!(module: $module, severity: $severity, verbosity: 0, $($text)+)
    };
    ($($text:tt)+) => {
        $crate::log!(module: "", severity: Info, verbosity: 0, $($text)+)
    };
}

/// Gets every line of the log.
pub type LogObserver = fn(&Record<'_>);

static OBSERVER: Mutex<LogObserver> = Mutex::new(print_record);

/// Sends the log to another function. [`print_record`] is the one at the start.
///
/// Another thread may still be in the old function after this.
#[doc(alias(
    "ReplaceDefaultLogObserver",
    "ResetDefaultLogObserver",
    "RegisterLogObserver",
    "UnregisterLogObserver"
))]
pub fn set_log_observer(observer: LogObserver) {
    *OBSERVER.lock() = observer;
}

const MESSAGE_SIZE: usize = 0x100;

#[doc(hidden)]
#[inline(never)]
pub fn write(record: &Record<'_>, message: fmt::Arguments<'_>) {
    let mut buffer = [0; MESSAGE_SIZE];
    let mut writer = BufferWriter::new(&mut buffer);
    // The writer does not fail. If a value cannot be formatted, the line ends there.
    let _ = fmt::write(&mut writer, message);
    let observer = *OBSERVER.lock();
    observer(&Record {
        message: valid_text(writer.as_bytes()),
        ..*record
    });
}

/// Drops a character at the end that was cut in two.
#[doc(alias = "GetValidSizeAsUtf8String")]
fn valid_text(text: &[u8]) -> &str {
    match str::from_utf8(text) {
        Ok(text) => text,
        Err(error) => str::from_utf8(&text[..error.valid_up_to()]).unwrap_or(""),
    }
}

static PROCESS_NAME: Mutex<&'static str> = Mutex::new("");

/// Returns the name of the program, for logs that contain it.
#[doc(alias = "GetProcessNamePointer")]
pub fn process_name() -> &'static str {
    *PROCESS_NAME.lock()
}

/// Sets the name of the program. The startup code does this.
pub fn set_process_name(name: &'static str) {
    *PROCESS_NAME.lock() = name;
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::string::String;
    use std::sync::Mutex;
    use std::vec::Vec;

    use super::*;

    type Line = (Severity, u8, String, u32, String);

    #[test]
    fn the_observer_gets_every_line() {
        static LINES: Mutex<Vec<Line>> = Mutex::new(Vec::new());

        set_log_observer(|record| {
            assert_eq!(record.file, file!());
            assert_eq!(record.path, module_path!());
            LINES.lock().unwrap().push((
                record.severity,
                record.verbosity,
                record.module.into(),
                record.line,
                record.message.into(),
            ));
        });
        let line = line!();
        log!("one {}", 1);
        log!(module: "test", severity: Error, "two");
        log!(module: "test", severity: Trace, verbosity: 2, "{line}");
        // Three bytes for every character, so the last one does not fit.
        log!("{}", "\u{20AC}".repeat(100));
        set_log_observer(print_record);
        log!("not for the observer");

        let expected = [
            (Severity::Info, 0, "", 1, "one 1".into()),
            (Severity::Error, 0, "test", 2, "two".into()),
            (Severity::Trace, 2, "test", 3, std::format!("{line}")),
            (Severity::Info, 0, "", 5, "\u{20AC}".repeat(85)),
        ];
        let expected = expected.map(|(severity, verbosity, module, offset, text)| {
            (severity, verbosity, module.into(), line + offset, text)
        });
        assert_eq!(*LINES.lock().unwrap(), expected);
    }
}
