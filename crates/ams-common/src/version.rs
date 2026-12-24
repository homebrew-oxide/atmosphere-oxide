// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

/// A version of three numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u8,
    pub minor: u8,
    pub micro: u8,
}

impl Version {
    pub const fn new(major: u8, minor: u8, micro: u8) -> Self {
        Self {
            major,
            minor,
            micro,
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.micro)
    }
}

/// The Atmosphere release that this code matches.
#[doc(alias = "ATMOSPHERE_RELEASE_VERSION")]
pub const RELEASE_VERSION: Version = Version::new(1, 12, 3);

/// The newest system version that this release supports.
#[doc(alias = "ATMOSPHERE_SUPPORTED_HOS_VERSION_MAJOR")]
pub const SUPPORTED_HOS_VERSION: Version = Version::new(23, 6, 0);

/// The commit that this was built from, for reports. Whoever builds a release sets it.
#[doc(alias = "ATMOSPHERE_GIT_REVISION")]
#[doc(alias = "GetGitRevision")]
pub const GIT_REVISION: &str = match option_env!("ATMOSPHERE_GIT_REVISION") {
    Some(revision) => revision,
    None => "unknown",
};
