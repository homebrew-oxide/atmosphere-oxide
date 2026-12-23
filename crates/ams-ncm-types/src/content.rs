// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_sf::values;
use ams_util::Uuid;
use bytemuck::{Pod, Zeroable};

use crate::open_enums;

macro_rules! uuids {
    ($($(#[$meta:meta])* pub struct $name:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
        #[repr(transparent)]
        pub struct $name(pub [u8; 16]);

        impl $name {
            pub const INVALID: Self = Self([0; 16]);

            pub const fn uuid(self) -> Uuid {
                Uuid(self.0)
            }

            /// Reads 32 digits, as in the names of files.
            #[doc(alias = "GetContentIdFromString")]
            pub fn parse(text: &[u8]) -> Option<Self> {
                let (pairs, []) = text.as_chunks::<2>() else {
                    return None;
                };
                let pairs: &[[u8; 2]; 16] = pairs.try_into().ok()?;
                let digit = |byte| char::from(byte).to_digit(16);
                let mut bytes = [0; 16];
                for (byte, &[high, low]) in bytes.iter_mut().zip(pairs) {
                    *byte = (digit(high)? << 4 | digit(low)?) as u8;
                }
                Some(Self(bytes))
            }
        }

        impl From<Uuid> for $name {
            fn from(uuid: Uuid) -> Self {
                Self(uuid.0)
            }
        }

        /// Prints 32 digits without dashes, as in the names of files.
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self)
            }
        }

        values!($name);
    )+};
}

uuids! {
    /// The ID of a content file, which is the start of its hash.
    #[doc(alias = "InvalidContentId")]
    pub struct ContentId;

    /// The ID of a content file that is not complete yet.
    #[doc(alias = "InvalidPlaceHolderId")]
    pub struct PlaceHolderId;
}

open_enums! {
    /// What a content file has.
    pub struct ContentType(u8) {
        META = 0,
        PROGRAM = 1,
        DATA = 2,
        CONTROL = 3,
        HTML_DOCUMENT = 4,
        LEGAL_INFORMATION = 5,
        DELTA_FRAGMENT = 6,
    }
}
