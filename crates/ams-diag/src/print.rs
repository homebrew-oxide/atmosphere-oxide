// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt::{self, Write};

use ams_os::{Mutex, system_tick, tick_to_time_span};
use ams_svc_user::output_debug_string;
use ams_util::{BufferWriter, TimeSpan};

use crate::{MESSAGE_SIZE, Record, Severity};

/// Colors, the time and the name of the module.
const DECORATION_SIZE: usize = 0x61;

const RESET: &str = "\x1B[0m";

fn color(severity: Severity) -> &'static str {
    match severity {
        Severity::Trace => "\x1B[90m",
        Severity::Info => "",
        Severity::Warn => "\x1B[33m",
        Severity::Error => "\x1B[31m",
        Severity::Fatal => "\x1B[41m\x1B[37m",
    }
}

fn format(output: &mut impl Write, record: &Record<'_>, time: TimeSpan) -> fmt::Result {
    let color = color(record.severity);
    output.write_str(color)?;
    // Shorter names are for the libraries themselves.
    if record.module.len() >= 2 {
        let time = time.as_millis();
        let (seconds, millis) = (time / 1000, time % 1000);
        let (minutes, seconds) = (seconds / 60, seconds % 60);
        let (hours, minutes) = (minutes / 60, minutes % 60);
        write!(
            output,
            "{hours}:{minutes:02}:{seconds:02}.{millis:03} [{:<5.63}] ",
            record.module
        )?;
    }
    let reset = if color.is_empty() { "" } else { RESET };
    writeln!(output, "{}{reset}", record.message)
}

/// Prints a line to the debug output of the kernel. Lines about a module begin with the time since
/// the start of the console and the name of the module.
#[doc(alias = "TentativeDefaultLogObserver")]
pub fn print_record(record: &Record<'_>) {
    // One call for the whole line, so that lines of other threads do not get into it.
    static BUFFER: Mutex<[u8; DECORATION_SIZE + MESSAGE_SIZE + 1]> =
        Mutex::new([0; DECORATION_SIZE + MESSAGE_SIZE + 1]);

    let mut buffer = BUFFER.lock();
    let mut writer = BufferWriter::new(&mut *buffer);
    let _ = format(&mut writer, record, tick_to_time_span(system_tick()));
    let _ = output_debug_string(writer.as_bytes());
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::string::String;

    use super::*;

    fn text(module: &str, severity: Severity) -> String {
        let mut text = String::new();
        let record = Record {
            severity,
            verbosity: 0,
            module,
            file: "",
            line: 0,
            path: "",
            message: "text",
        };
        let time = TimeSpan::from_millis(((25 * 60 + 2) * 60 + 3) * 1000 + 4);
        format(&mut text, &record, time).unwrap();
        text
    }

    #[test]
    fn decorates_lines() {
        assert_eq!(text("", Severity::Info), "text\n");
        assert_eq!(text("$", Severity::Info), "text\n");
        assert_eq!(text("", Severity::Warn), "\x1B[33mtext\x1B[0m\n");
        assert_eq!(text("lm", Severity::Info), "25:02:03.004 [lm   ] text\n");
        assert_eq!(
            text("loader", Severity::Fatal),
            "\x1B[41m\x1B[37m25:02:03.004 [loader] text\x1B[0m\n"
        );
    }

    #[test]
    fn decoration_fits() {
        let long = text(&"m".repeat(100), Severity::Fatal);
        assert!(long.contains(&std::format!("[{}]", "m".repeat(63))));
        assert!(long.len() - "text\n".len() <= DECORATION_SIZE + 1);
    }
}
