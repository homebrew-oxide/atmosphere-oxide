// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

ams_util::bit_pack! {
    /// The version of the kernel interface, as in the capabilities of a process.
    #[derive(PartialEq, Eq, PartialOrd, Ord)]
    pub struct KernelVersion(u32) {
        pub minor / with_minor: 0, 4 => u32;
        pub major / with_major: 4, 13 => u32;
    }
}

impl KernelVersion {
    /// The oldest version that a program can ask for.
    #[doc(alias = "RequiredKernelVersion")]
    pub const REQUIRED: Self = Self::encode(3, 0);

    /// The newest version that the kernel supports.
    #[doc(alias = "SupportedKernelVersion")]
    pub const SUPPORTED: Self = Self::from_sdk(23, 2);

    #[doc(alias = "EncodeKernelVersion")]
    pub const fn encode(major: u32, minor: u32) -> Self {
        Self::new().with_major(major).with_minor(minor)
    }

    /// Returns the kernel version that belongs to an SDK.
    #[doc(alias = "ConvertToSvcMajorVersion")]
    #[doc(alias = "ConvertToSvcMinorVersion")]
    pub const fn from_sdk(major: u32, minor: u32) -> Self {
        Self::encode(major + 4, minor)
    }

    #[doc(alias = "ConvertToSdkMajorVersion")]
    pub const fn sdk_major(self) -> u32 {
        self.major() - 4
    }

    #[doc(alias = "ConvertToSdkMinorVersion")]
    pub const fn sdk_minor(self) -> u32 {
        self.minor()
    }
}
