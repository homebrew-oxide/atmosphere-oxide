// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// The offset of the PMC scratch register that keeps an [`ErrorInfo`] across a
/// reboot.
#[doc(alias = "PKG1_SECURE_MONITOR_PMC_ERROR_SCRATCH")]
pub const PMC_ERROR_SCRATCH_OFFSET: usize = 0x840;

/// The color of the screen for an error, with four bits each for blue, green
/// and red.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorColor(pub u32);

impl ErrorColor {
    pub const BLACK: Self = Self(0x000);
    pub const RED: Self = Self(0x00F);
    pub const YELLOW: Self = Self(0x0FF);
    pub const ORANGE: Self = Self(0x07F);
    pub const BLUE: Self = Self(0xF00);
    pub const LIGHT_BLUE: Self = Self(0xFF0);
    pub const PINK: Self = Self(0xF7F);
    pub const PURPLE: Self = Self(0xF0A);
}

/// Why the console rebooted, with a color for the error screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorInfo(pub u32);

macro_rules! errors {
    ($($name:ident $constant:ident = $value:literal, $color:ident;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum ErrorReason {
            $($name = $value,)*
            /// The kernel chooses the color.
            KernelPanic = 0x40,
        }

        impl ErrorReason {
            const ALL: &[Self] = &[$(Self::$name,)* Self::KernelPanic];
        }

        impl ErrorInfo {
            $(pub const $constant: Self = Self::new(ErrorColor::$color, ErrorReason::$name);)*
        }
    };
}

errors! {
    None NONE = 0x00, BLACK;
    InvalidPackage2Signature INVALID_PACKAGE2_SIGNATURE = 0x01, BLUE;
    InvalidPackage2Meta INVALID_PACKAGE2_META = 0x02, BLUE;
    InvalidPackage2Version INVALID_PACKAGE2_VERSION = 0x03, BLUE;
    InvalidPackage2Payload INVALID_PACKAGE2_PAYLOAD = 0x04, BLUE;
    UnknownSmc UNKNOWN_SMC = 0x05, LIGHT_BLUE;
    UnknownAbort UNKNOWN_ABORT = 0x06, YELLOW;
    InvalidCoreContext INVALID_CORE_CONTEXT = 0x07, PINK;
    InvalidSecurityEngineStickyBits INVALID_SECURITY_ENGINE_STICKY_BITS = 0x08, PINK;
    UnexpectedReset UNEXPECTED_RESET = 0x09, PINK;
    Exception EXCEPTION = 0x10, ORANGE;
    TransitionToSafeMode TRANSITION_TO_SAFE_MODE = 0x20, BLACK;
    SecureInitializerReboot SECURE_INITIALIZER_REBOOT = 0x21, BLACK;
    SdmmcError SDMMC_ERROR = 0x30, PURPLE;
    InvalidDramId INVALID_DRAM_ID = 0x31, PURPLE;
    InvalidPackage2 INVALID_PACKAGE2 = 0x32, PURPLE;
    InvalidBct INVALID_BCT = 0x33, PURPLE;
    InvalidGpt INVALID_GPT = 0x34, PURPLE;
    FailedToTransitionToSafeMode FAILED_TO_TRANSITION_TO_SAFE_MODE = 0x35, PURPLE;
    ActivityMonitorInterrupt ACTIVITY_MONITOR_INTERRUPT = 0x36, PURPLE;
}

impl ErrorInfo {
    pub const fn new(color: ErrorColor, reason: ErrorReason) -> Self {
        Self(color.0 << 20 | reason as u32)
    }

    #[doc(alias = "MakeKernelPanicResetInfo")]
    pub const fn kernel_panic(color: ErrorColor) -> Self {
        Self::new(color, ErrorReason::KernelPanic)
    }

    /// Returns nothing for a reason that is not known.
    #[doc(alias = "GetErrorReason")]
    pub fn reason(self) -> Option<ErrorReason> {
        let mut reasons = ErrorReason::ALL.iter().copied();
        reasons.find(|reason| *reason as u32 == self.0 & 0xFF)
    }

    pub const fn color(self) -> ErrorColor {
        ErrorColor(self.0 >> 20)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_errors() {
        assert_eq!(ErrorInfo::INVALID_PACKAGE2_META.0, 0xF000_0002);
        assert_eq!(ErrorInfo::EXCEPTION.0, 0x07F0_0010);
        let panic = ErrorInfo::kernel_panic(ErrorColor(0x123));
        assert_eq!(panic.0, 0x1230_0040);
        assert_eq!(panic.reason(), Some(ErrorReason::KernelPanic));
        assert_eq!(panic.color(), ErrorColor(0x123));
        assert_eq!(ErrorInfo(0x0F).reason(), None);
    }
}
