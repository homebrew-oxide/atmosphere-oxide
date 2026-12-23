// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt::{self, Write};

use ams_common::FatalErrorContext;
use ams_results::{Error, fs, svc};

const AMS_MITM: u64 = 0x0100_4154_4D53_0000;
const BOOT: u64 = 0x0100_0000_0000_0005;

const ARCHIVE_BITS: &str = "\
The atmosphere directory may improperly have archive bits set.
Please try running an archive bit fixer tool (for example, the one in Hekate).
";
const NO_EXFAT: &str = "\
Your console has non-exFAT firmware installed, but your SD card
is formatted as exFAT. Format your SD card as FAT32, or manually
flash exFAT firmware to package2.
";
const PARTIAL_UPDATE: &str = "\
A partial update may have been improperly performed.
To fix, try manually flashing latest package2 to MMC.
";

#[doc(alias = "GetErrorDescription")]
const fn description(error: u32) -> &'static str {
    match error {
        0x100 => "Instruction Abort",
        FatalErrorContext::DATA_ABORT_ERROR_DESC => "Data Abort",
        0x102 => "PC Misalignment",
        0x103 => "SP Misalignment",
        0x104 => "Trap",
        0x106 => "SError",
        0x301 => "Bad SVC",
        FatalErrorContext::KERNEL_PANIC_DESC => "Kernel Panic",
        FatalErrorContext::STACK_OVERFLOW_ERROR_DESC => "Stack overflow",
        FatalErrorContext::STD_ABORT_ERROR_DESC => "std::abort() called",
        _ => "Unknown",
    }
}

/// Finds the way out of errors that are well known.
#[doc(alias = "PrintSuggestedErrorFix")]
fn suggestion(context: &FatalErrorContext) -> Option<&'static str> {
    if context.error_desc != FatalErrorContext::STD_ABORT_ERROR_DESC {
        return None;
    }
    let is = |register: u64, error: Error| register as u32 == error.raw();
    match context.program_id {
        AMS_MITM if is(context.registers[0], fs::PATH_NOT_FOUND) => {
            // It could not make its backup. The path of it is on the stack.
            const PATH: &[u8] = b"automatic_backups/X";
            let size = context
                .stack_dump
                .len()
                .min(context.stack_dump_size as usize);
            let mut parts = context.stack_dump[..size].windows(PATH.len());
            parts.any(|part| part == PATH).then_some(ARCHIVE_BITS)
        }
        AMS_MITM if is(context.registers[0], fs::EX_FAT_UNAVAILABLE) => Some(NO_EXFAT),
        // The kernel is too old for the system call of this program.
        BOOT => {
            let mut arguments = context.registers[..8].iter();
            let has_error = arguments.any(|register| is(*register, svc::NOT_FOUND));
            has_error.then_some(PARTIAL_UPDATE)
        }
        _ => None,
    }
}

/// Writes what a user needs to know about a crash.
///
/// `saved` is the outcome of saving the report on the SD card.
#[doc(alias = "ShowFatalError")]
pub fn write_crash_report(
    output: &mut impl Write,
    context: &FatalErrorContext,
    saved: Result<(), Error>,
) -> fmt::Result {
    let error = context.error_desc;
    writeln!(output, "A fatal error occurred when running Atmosphère.")?;
    writeln!(output, "Program ID: {:016x}", context.program_id)?;
    writeln!(output, "Error Desc: {} ({error:#x})\n", description(error))?;
    match saved {
        Ok(()) => writeln!(
            output,
            "Report saved to /atmosphere/fatal_errors/report_{:016x}.bin",
            context.report_identifier
        )?,
        Err(error) => writeln!(
            output,
            "Failed to save report to the SD card! ({:08x})",
            error.raw()
        )?,
    }
    if let Some(suggestion) = suggestion(context) {
        output.write_str(suggestion)?;
    }
    writeln!(output, "\nPress POWER to reboot.")
}

#[cfg(test)]
mod tests {
    use std::string::String;

    use bytemuck::Zeroable;

    use super::*;

    fn report(context: &FatalErrorContext, saved: Result<(), Error>) -> String {
        let mut text = String::new();
        write_crash_report(&mut text, context, saved).unwrap();
        text
    }

    fn abort(program_id: u64, register: usize, error: Error) -> FatalErrorContext {
        let mut context = FatalErrorContext {
            error_desc: 0xFFE,
            program_id,
            ..FatalErrorContext::zeroed()
        };
        context.registers[register] = error.raw().into();
        context
    }

    #[test]
    fn describes_a_crash() {
        let context = FatalErrorContext {
            error_desc: 0x101,
            program_id: 0x0100_0000_0000_1000,
            report_identifier: 0xAB,
            ..FatalErrorContext::zeroed()
        };
        assert_eq!(
            report(&context, Ok(())),
            "A fatal error occurred when running Atmosphère.\n\
             Program ID: 0100000000001000\n\
             Error Desc: Data Abort (0x101)\n\n\
             Report saved to /atmosphere/fatal_errors/report_00000000000000ab.bin\n\
             \nPress POWER to reboot.\n"
        );
        let text = report(&context, Err(fs::PATH_NOT_FOUND));
        assert!(text.contains("SD card! (00000202)\n"));
    }

    #[test]
    fn suggests_fixes() {
        let mut context = abort(AMS_MITM, 0, fs::PATH_NOT_FOUND);
        assert!(suggestion(&context).is_none());
        context.stack_dump[0x40..][..19].copy_from_slice(b"automatic_backups/X");
        context.stack_dump_size = 0x52;
        assert!(suggestion(&context).is_none());
        // More than there is.
        context.stack_dump_size = u64::MAX;
        assert_eq!(suggestion(&context), Some(ARCHIVE_BITS));

        let context = abort(AMS_MITM, 0, fs::EX_FAT_UNAVAILABLE);
        assert_eq!(suggestion(&context), Some(NO_EXFAT));
        let context = abort(BOOT, 7, svc::NOT_FOUND);
        assert_eq!(suggestion(&context), Some(PARTIAL_UPDATE));
        assert!(suggestion(&abort(BOOT, 8, svc::NOT_FOUND)).is_none());
    }
}
