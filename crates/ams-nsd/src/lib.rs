// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The environment of Nintendo's servers that a console uses. Its name is a part of the names of
//! the servers, such as `receive-lp1.dg.srv.nintendo.net`.

#![no_std]
#![forbid(unsafe_code)]

/// The name of an environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvironmentIdentifier(&'static str);

impl EnvironmentIdentifier {
    /// The name and the key of the setting for developers with the identifier.
    pub const SETTING: (&'static str, &'static str) = ("nsd", "environment_identifier");

    /// The environment of consoles from a shop.
    #[doc(alias = "EnvironmentIdentifierOfProductDevice")]
    pub const PRODUCT: Self = Self("lp1");
    /// The environment of consoles for developers.
    #[doc(alias = "EnvironmentIdentifierOfNotProductDevice")]
    pub const NOT_PRODUCT: Self = Self("dd1");

    /// Finds the environment for the value of [`Self::SETTING`], which ends with a zero.
    ///
    /// Returns `None` if there is no such environment.
    #[doc(alias = "GetEnvironmentIdentifierFromSettings")]
    pub fn from_setting(value: &[u8]) -> Option<Self> {
        let name = value.split(|&byte| byte == 0).next()?;
        [Self::PRODUCT, Self::NOT_PRODUCT]
            .into_iter()
            .find(|identifier| identifier.as_str().as_bytes() == name)
    }

    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_two_environments() {
        for (value, expected) in [
            (b"lp1\0".as_slice(), Some(EnvironmentIdentifier::PRODUCT)),
            (b"dd1\0\0\0\0\0", Some(EnvironmentIdentifier::NOT_PRODUCT)),
            (b"lp1", Some(EnvironmentIdentifier::PRODUCT)),
            (b"lp10\0", None),
            (b"lp\0", None),
            (b"", None),
        ] {
            assert_eq!(EnvironmentIdentifier::from_setting(value), expected);
        }
    }
}
