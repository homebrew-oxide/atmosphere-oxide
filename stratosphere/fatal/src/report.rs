// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The report about a crash on the SD card.

use alloc::boxed::Box;
use alloc::string::String;
use core::fmt::{self, Write};

use ams_common::{GIT_REVISION, RELEASE_VERSION};
use ams_fatal::{Architecture, aarch32, aarch64};
use ams_fs::{CreateOption, File, FileSystem, OpenMode, Path, PathBuf, WriteOption};
use ams_results::Result;

use crate::crash::{Crash, DUMP_SIZE, Incident};

const DIRECTORIES: [&str; 3] = [
    "/atmosphere",
    "/atmosphere/fatal_reports",
    "/atmosphere/fatal_reports/dumps",
];

/// A new file that grows with every write.
struct Report {
    file: Box<dyn File>,
    offset: i64,
}

impl Report {
    /// Fails if there is a file at the path.
    fn create(file_system: &dyn FileSystem, path: fmt::Arguments<'_>) -> Result<Self> {
        let path = PathBuf::fixed(path)?;
        file_system.create_file(path.as_path(), 0, CreateOption::empty())?;
        let mode = OpenMode::WRITE | OpenMode::ALLOW_APPEND;
        let file = file_system.open_file(path.as_path(), mode)?;
        Ok(Self { file, offset: 0 })
    }

    /// Leaves out what cannot be written. The rest can still help.
    fn write(&mut self, bytes: &[u8]) {
        let result = self.file.write(self.offset, bytes, WriteOption::FLUSH);
        if result.is_ok() {
            self.offset += bytes.len() as i64;
        }
    }

    fn write_registers<V: fmt::LowerHex + Copy>(
        &mut self,
        registers: impl Iterator<Item = (&'static str, Option<V>)>,
        base_address: V,
        stack_trace: &[V],
    ) {
        // Two digits for each byte.
        let width = size_of::<V>() * 2;
        self.write(b"General Purpose Registers:\n");
        for (name, value) in registers {
            if let Some(value) = value {
                let _ = writeln!(
                    self,
                    "        {name:>3}:                     {value:0width$x}"
                );
            }
        }
        let _ = writeln!(
            self,
            "Start Address:                   {base_address:0width$x}"
        );
        self.write(b"Stack Trace:\n");
        for (index, address) in stack_trace.iter().enumerate() {
            let _ = writeln!(
                self,
                "        ReturnAddress[{index:02}]:       {address:0width$x}"
            );
        }
    }

    fn write_dump(&mut self, title: &str, address: u64, dump: &[u8; DUMP_SIZE]) {
        let _ = writeln!(
            self,
            "{title:<42}00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f"
        );
        for (address, row) in (address..).step_by(0x10).zip(dump.as_chunks::<0x10>().0) {
            let _ = writeln!(self, "{:29}{address:012x}{}", "", Row(row));
        }
    }
}

/// Every call for a whole line becomes one write.
impl Write for Report {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.write(text.as_bytes());
        Ok(())
    }

    fn write_fmt(&mut self, arguments: fmt::Arguments<'_>) -> fmt::Result {
        let mut line = String::new();
        line.write_fmt(arguments)?;
        self.write_str(&line)
    }
}

/// Bytes with a space before each of them.
struct Row<'a>(&'a [u8]);

impl fmt::Display for Row<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, " {byte:02x}"))
    }
}

fn write_text(report: &mut Report, incident: &Incident) {
    let Incident { crash, config, .. } = incident;
    let error = crash.error;

    report.write("Atmosphère Fatal Report (v1.1):\n".as_bytes());
    let _ = writeln!(
        report,
        "Result:                          0x{:X} (2{:03}-{:04})\n",
        error.raw(),
        error.module().number(),
        error.description()
    );
    let _ = writeln!(
        report,
        "Program ID:                      {:016x}",
        crash.program_id.0
    );
    if !crash.process_name().is_empty() {
        let title: &[u8] = b"Process Name:                    ";
        report.write(&[title, crash.process_name(), b"\n"].concat());
    }
    let title: &[u8] = b"Firmware:                        ";
    let version = config.firmware_version.display_version();
    let mut release = String::new();
    let _ = writeln!(release, " (Atmosphère {RELEASE_VERSION}-{GIT_REVISION})");
    report.write(&[title, version, release.as_bytes()].concat());

    match crash.cpu_context.architecture {
        Architecture::AARCH32 => {
            let context = crash.cpu_context.aarch32();
            let registers = aarch32::Register::GENERAL_PURPOSE.iter();
            report.write_registers(
                registers.map(|&register| (register.name(), context.get(register))),
                context.base_address,
                context.stack_trace(),
            );
        }
        _ => {
            let context = crash.cpu_context.aarch64();
            let registers = aarch64::Register::GENERAL_PURPOSE.iter();
            report.write_registers(
                registers.map(|&register| (register.name(), context.get(register))),
                context.base_address,
                context.stack_trace(),
            );
        }
    }

    if crash.stack_dump_size != 0 {
        report.write_dump("Stack Dump:", crash.stack_dump_address, &crash.stack_dump);
    }
    if crash.tls_address != 0 {
        let _ = writeln!(
            report,
            "TLS Address:                 {:016x}",
            crash.tls_address
        );
        report.write_dump("TLS Dump:", crash.tls_address, &crash.tls_dump);
    }
}

/// Writes a file with text for people and one with the memory of the program.
#[doc(alias = "SaveReportToSdCard")]
fn save(file_system: &dyn FileSystem, timestamp: u64, incident: &Incident) {
    let crash: &Crash = &incident.crash;
    for path in DIRECTORIES {
        let _ = file_system.create_directory(Path::from_static(path));
    }

    let name = format_args!("{timestamp:011}_{:016x}", crash.program_id.0);
    let path = format_args!("/atmosphere/fatal_reports/{name}.log");
    if let Ok(mut report) = Report::create(file_system, path) {
        write_text(&mut report, incident);
    }

    let path = format_args!("/atmosphere/fatal_reports/dumps/{name}.bin");
    if let Ok(mut report) = Report::create(file_system, path) {
        report.write(&crash.tls_dump);
        if crash.stack_dump_size != 0 {
            report.write(&crash.stack_dump[..crash.stack_dump_size]);
        }
    }
}

/// Writes the report, unless `creport` did so. The name of the files has the time.
#[doc(alias = "ErrorReportTask")]
pub fn write_report(
    file_system: &dyn FileSystem,
    timestamp: impl FnOnce() -> u64,
    incident: &Incident,
) {
    if !incident.crash.is_creport {
        save(file_system, timestamp(), incident);
    }
    incident.report_done.signal();
}
