// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

/// A 128-bit identifier, printed as `XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Uuid(pub [u8; 16]);

impl Uuid {
    /// The identifier with only zero bytes.
    #[doc(alias = "InvalidUuid")]
    pub const INVALID: Self = Self([0; 16]);

    /// The length of the text form.
    pub const STRING_LEN: usize = 36;

    /// Parses the text form. Upper and lower case digits are accepted.
    #[doc(alias = "FromString")]
    pub fn parse(text: &[u8]) -> Option<Self> {
        let text: &[u8; Self::STRING_LEN] = text.try_into().ok()?;
        let digit = |index: usize| char::from(text[index]).to_digit(16);

        let mut bytes = [0; 16];
        let mut index = 0;
        for (i, byte) in bytes.iter_mut().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                if text[index] != b'-' {
                    return None;
                }
                index += 1;
            }
            *byte = (digit(index)? << 4 | digit(index + 1)?) as u8;
            index += 2;
        }
        Some(Self(bytes))
    }
}

impl fmt::Display for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, byte) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}
