// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Logs, and observers for them and for panics.
//!
//! [`log!`] prints a line to the debug output of the kernel. A program can also get the lines with
//! [`register_log_observer`], or replace what prints them.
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
//!
//! [`register_abort_observer`] adds a function that runs when the program panics:
//!
//! ```
//! use ams_diag::{AbortObserver, register_abort_observer};
//!
//! static SAVE_LOG: AbortObserver = AbortObserver::new(|info| {
//!     // The program ends after this.
//!     ams_diag::log!("saving the log: {}", info.message);
//! });
//! register_abort_observer(&SAVE_LOG);
//! ```

#![no_std]
#![forbid(unsafe_code)]

mod abort;
mod observer;
mod print;

use core::fmt;

use ams_os::Mutex;
use ams_util::BufferWriter;

pub use abort::{
    AbortInfo, AbortObserver, enable_default_abort_observer, notify_abort, register_abort_observer,
    register_sdk_abort_observer, unregister_abort_observer, unregister_sdk_abort_observer,
};
pub use observer::Observer;
pub use print::print_record;

use observer::ObserverList;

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
pub type LogObserver = Observer<fn(&Record<'_>)>;

static OBSERVERS: ObserverList<fn(&Record<'_>)> = ObserverList::new();
static DEFAULT: Mutex<fn(&Record<'_>)> = Mutex::new(print_record);

/// Adds an observer for the log. They get every line in the order of their registration, after the
/// default one.
///
/// # Panics
///
/// Panics if the observer is registered already.
#[doc(alias = "RegisterLogObserver")]
pub fn register_log_observer(observer: &'static LogObserver) {
    let is_new = OBSERVERS.register(observer);
    assert!(is_new, "the observer is registered already");
}

/// Removes an observer. Another thread may still be in it after this.
///
/// # Panics
///
/// Panics if the observer is not registered.
#[doc(alias = "UnregisterLogObserver")]
pub fn unregister_log_observer(observer: &'static LogObserver) {
    let was_registered = OBSERVERS.unregister(observer);
    assert!(was_registered, "the observer is not registered");
}

/// Replaces the function that prints the log. [`print_record`] is the one at the start.
#[doc(alias("ReplaceDefaultLogObserver", "ResetDefaultLogObserver"))]
pub fn replace_default_log_observer(print: fn(&Record<'_>)) {
    *DEFAULT.lock() = print;
}

const MESSAGE_SIZE: usize = 0x100;

#[doc(hidden)]
#[doc(alias = "CallAllLogObserver")]
#[inline(never)]
pub fn write(record: &Record<'_>, message: fmt::Arguments<'_>) {
    let mut buffer = [0; MESSAGE_SIZE];
    let mut writer = BufferWriter::new(&mut buffer);
    // The writer does not fail. If a value cannot be formatted, the line ends there.
    let _ = fmt::write(&mut writer, message);
    let record = Record {
        message: valid_text(writer.as_bytes()),
        ..*record
    };
    let print = *DEFAULT.lock();
    print(&record);
    OBSERVERS.for_each(|observer| observer(&record));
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
    fn observers_get_every_line() {
        static LINES: Mutex<Vec<Line>> = Mutex::new(Vec::new());
        static PRINTED: Mutex<usize> = Mutex::new(0);
        static OBSERVER: LogObserver = Observer::new(|record| {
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

        register_log_observer(&OBSERVER);
        replace_default_log_observer(|_| {
            // The default observer is the first one.
            assert_eq!(*PRINTED.lock().unwrap(), LINES.lock().unwrap().len());
            *PRINTED.lock().unwrap() += 1;
        });
        let line = line!();
        log!("one {}", 1);
        log!(module: "test", severity: Error, "two");
        log!(module: "test", severity: Trace, verbosity: 2, "{line}");
        // Three bytes for every character, so the last one does not fit.
        log!("{}", "\u{20AC}".repeat(100));
        unregister_log_observer(&OBSERVER);
        replace_default_log_observer(print_record);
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
        assert_eq!(*PRINTED.lock().unwrap(), 4);
    }
}
