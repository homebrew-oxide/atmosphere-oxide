// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt::{self, Write};

use crate::file::ReportFile;
use crate::modules::Module;
use crate::process::Process;
use crate::until_zero;

/// Writes the text of a report. Names of programs can have any bytes.
pub(crate) struct ReportWriter<'a> {
    pub file: ReportFile<'a>,
    pub process: &'a Process,
    pub modules: &'a [Module],
}

impl ReportWriter<'_> {
    /// Lets `write!` work with this. Errors do not matter here.
    #[doc(alias = "WriteFormat")]
    pub fn write_fmt(&mut self, arguments: fmt::Arguments<'_>) {
        struct Adapter<'a, 'b>(&'a mut ReportFile<'b>);

        impl Write for Adapter<'_, '_> {
            fn write_str(&mut self, text: &str) -> fmt::Result {
                self.0.write(text.as_bytes());
                Ok(())
            }
        }

        let _ = Adapter(&mut self.file).write_fmt(arguments);
    }

    /// Writes a label, the text before the first zero, and the end of the line.
    pub fn line(&mut self, label: &str, text: &[u8]) {
        self.file.write(label.as_bytes());
        self.file.write(until_zero(text));
        self.file.write(b"\n");
    }

    /// Writes a line with an address, and the module and the function that it is in.
    #[doc(alias = "GetFormattedAddressString")]
    pub fn address(&mut self, label: fmt::Arguments<'_>, address: u64) {
        write!(self, "{label}{address:016x}");
        let mut modules = self.modules.iter();
        if let Some(module) = modules.find(|module| module.contains(address)) {
            self.file.write(b" (");
            self.file.write(module.name());
            write!(self, " + {:#x})", address - module.start);
            if let Some((start, name)) = module.function(self.process, address) {
                self.file.write(b" (");
                self.file.write(until_zero(&name));
                write!(self, " + {:#x})", address - start);
            }
        }
        self.file.write(b"\n");
    }

    /// Writes bytes as hexadecimal digits, 32 per line.
    #[doc(alias = "DumpMemory")]
    pub fn dump(&mut self, label: &str, data: &[u8]) {
        for (index, line) in data.chunks(0x20).enumerate() {
            match index {
                0 => self.file.write(label.as_bytes()),
                _ => write!(self, "{:1$}", "", label.len()),
            }
            for byte in line {
                write!(self, "{byte:02X}");
            }
            self.file.write(b"\n");
        }
    }

    /// Writes 0x100 bytes in the style of a hex editor.
    pub fn table(&mut self, address: u64, data: &[u8; 0x100]) {
        for (address, line) in (address..).step_by(0x10).zip(data.chunks(0x10)) {
            write!(self, "                                 {address:012x}");
            for byte in line {
                write!(self, " {byte:02x}");
            }
            self.file.write(b"\n");
        }
    }
}
