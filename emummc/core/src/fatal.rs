// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

use ams_common::FatalErrorContext;
use bytemuck::Zeroable;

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

    /// Returns the report for the crash screen.
    #[doc(alias = "atmosphere_fatal_error_ctx")]
    pub fn report(self) -> FatalErrorContext {
        FatalErrorContext {
            magic: FatalErrorContext::MAGIC,
            error_desc: self as u32,
            program_id: Self::PROGRAM_ID,
            ..FatalErrorContext::zeroed()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_match_upstream() {
        assert_eq!(FatalReason::BadResult as u32, 7);
        assert_eq!(FatalReason::InvalidEnum as u32, 15);
        let report = FatalReason::GetConfig.report();
        assert!(report.is_valid());
        assert_eq!(
            (report.error_desc, report.program_id),
            (8, 0x0100_0000_0000_0000)
        );
    }
}
