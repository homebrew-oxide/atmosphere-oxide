// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_sf::{TargetFirmware, values};
use bytemuck::{Pod, Zeroable};

macro_rules! languages {
    ($($(#[$meta:meta])* $name:ident: $code:literal,)+) => {
        /// A language of the system.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Language {
            $($(#[$meta])* $name,)+
        }

        impl Language {
            /// All languages in the order of their numbers.
            pub const ALL: &'static [Self] = &[$(Self::$name),+];

            pub const fn code(self) -> LanguageCode {
                match self {
                    $(Self::$name => LanguageCode::new($code),)+
                }
            }
        }
    };
}

languages! {
    Japanese: "ja",
    AmericanEnglish: "en-US",
    French: "fr",
    German: "de",
    Italian: "it",
    Spanish: "es",
    Chinese: "zh-CN",
    Korean: "ko",
    Dutch: "nl",
    Portuguese: "pt",
    Russian: "ru",
    Taiwanese: "zh-TW",
    BritishEnglish: "en-GB",
    CanadianFrench: "fr-CA",
    LatinAmericanSpanish: "es-419",
    /// Since 4.0.0.
    SimplifiedChinese: "zh-Hans",
    /// Since 4.0.0.
    TraditionalChinese: "zh-Hant",
    /// Since 10.1.0.
    #[doc(alias = "Language_PortugueseBr")]
    BrazilianPortuguese: "pt-BR",
}

/// The short name of a [`Language`], such as `en-US`. Unused bytes are zero.
#[derive(Clone, Copy, Default, Pod, Zeroable)]
#[repr(C, align(8))]
pub struct LanguageCode(pub [u8; 8]);

values!(LanguageCode);

impl LanguageCode {
    /// Takes the first eight bytes of the name.
    #[doc(alias = "Encode")]
    pub const fn new(name: &str) -> Self {
        Self::from_bytes(name.as_bytes())
    }

    /// Takes the first eight bytes.
    pub const fn from_bytes(name: &[u8]) -> Self {
        let mut code = [0; 8];
        let mut i = 0;
        while i < code.len() && i < name.len() {
            code[i] = name[i];
            i += 1;
        }
        Self(code)
    }

    /// Returns the name without the zeros at the end.
    pub fn as_bytes(&self) -> &[u8] {
        crate::types::until_zero(&self.0)
    }

    /// Returns whether a version of the system knows this language.
    #[doc(alias(
        "IsValidLanguageCode",
        "IsValidLanguageCodeDeprecated",
        "IsValidLanguageCodeDeprecated2"
    ))]
    pub fn is_valid(&self, version: TargetFirmware) -> bool {
        let newer = match version {
            _ if version >= TargetFirmware::V10_1_0 => 0,
            _ if version >= TargetFirmware::V4_0_0 => 1,
            _ => 3,
        };
        Language::ALL[..Language::ALL.len() - newer]
            .iter()
            .any(|language| language.code() == *self)
    }
}

/// Does not look at bytes after the first zero.
impl PartialEq for LanguageCode {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl Eq for LanguageCode {}

impl fmt::Debug for LanguageCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LanguageCode({})", self.as_bytes().escape_ascii())
    }
}
