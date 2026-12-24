// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

use alloc::string::String;
use core::fmt::{Arguments, Write};

/// The longest log in bytes. What does not fit is cut off.
const CAPACITY: usize = 0xFFF;
/// The longest text that is added at once.
const ENTRY_CAPACITY: usize = 0xFF;

/// The text that a menu shows about its work.
#[derive(Debug, Default)]
pub(crate) struct Log(String);

impl Log {
    pub(crate) fn add(&mut self, text: Arguments<'_>) {
        let start = self.0.len();
        // Writing to a string cannot fail.
        let _ = self.0.write_fmt(text);
        let end = CAPACITY.min(start + ENTRY_CAPACITY);
        self.0.truncate(self.0.floor_char_boundary(end));
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}
