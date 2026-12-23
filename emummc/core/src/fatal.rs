// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

use ams_common::FatalErrorContext;

/// Why emuMMC stopped the console. The crash screen shows the number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum FatalReason {
    InitMmc = 0,
    InitSd,
    InvalidAccessor,
    ReadNoAccessor,
    WriteNoAccessor,
    IoMappingLegacy,
    UnknownVersion,
    BadResult,
    GetConfig,
    OpenAccessor,
    CloseAccessor,
    IoMapping,
    FatfsMount,
    FatfsFileOpen,
    FatfsMemExhaustion,
    InvalidEnum,
}

impl FatalReason {
    /// The file system process.
    const PROGRAM_ID: u64 = 0x0100_0000_0000_0000;
}

/// Memory for the report for the crash screen. It is always in one page, as the
/// secure monitor demands.
#[derive(Debug)]
#[repr(align(0x800))]
pub struct ReportBuffer([u8; size_of::<FatalErrorContext>()]);

impl ReportBuffer {
    pub const fn new() -> Self {
        Self([0; _])
    }

    /// Creates the report in place, because it is large for a stack.
    #[doc(alias = "atmosphere_fatal_error_ctx")]
    pub fn fill(&mut self, reason: FatalReason) -> &FatalErrorContext {
        self.0.fill(0);
        let report: &mut FatalErrorContext = bytemuck::from_bytes_mut(&mut self.0);
        report.magic = FatalErrorContext::MAGIC;
        report.error_desc = reason as u32;
        report.program_id = FatalReason::PROGRAM_ID;
        report
    }
}

impl Default for ReportBuffer {
    fn default() -> Self {
        Self::new()
    }
}

const _: () = assert!(size_of::<ReportBuffer>() == 0x800);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_match_upstream() {
        assert_eq!(FatalReason::BadResult as u32, 7);
        assert_eq!(FatalReason::InvalidEnum as u32, 15);
        let mut buffer = ReportBuffer::new();
        buffer.fill(FatalReason::InitSd);
        let report = buffer.fill(FatalReason::GetConfig);
        assert!(report.is_valid());
        assert_eq!(
            (report.error_desc, report.program_id),
            (8, 0x0100_0000_0000_0000)
        );
    }
}
