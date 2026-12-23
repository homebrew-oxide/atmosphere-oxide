// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_util::format_to;

const ENTRY_COUNT: usize = 16;
const ENTRY_SIZE: usize = 0x20;

/// The last failures of a device as text.
pub struct Logger {
    /// Zero terminated texts. The oldest one gets replaced first.
    entries: [[u8; ENTRY_SIZE]; ENTRY_COUNT],
    next: usize,
    seconds: fn() -> u32,
}

impl Logger {
    /// Creates an empty log. `seconds` returns the time since the start of the
    /// system.
    pub const fn new(seconds: fn() -> u32) -> Self {
        Self {
            entries: [[0; ENTRY_SIZE]; ENTRY_COUNT],
            next: 0,
            seconds,
        }
    }

    pub(crate) fn push(&mut self, text: fmt::Arguments<'_>) {
        format_to(&mut self.entries[self.next], text);
        self.next = (self.next + 1) % ENTRY_COUNT;
    }

    pub(crate) fn push_time(&mut self) {
        self.push(format_args!("{}", (self.seconds)()));
    }

    #[doc(alias = "HasLog")]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries[self.last()][0] == 0
    }

    /// Moves all entries that fit into `buffer`, newest first, and drops the
    /// others.
    ///
    /// Returns the size of the text with its zero byte.
    #[doc(alias = "GetAndClearLogs")]
    pub(crate) fn take(&mut self, buffer: &mut [u8]) -> usize {
        const SEPARATOR: &[u8] = b", ";

        let mut len = 0;
        for _ in 0..ENTRY_COUNT {
            self.next = self.last();
            let entry = &self.entries[self.next];
            let text = &entry[..entry.iter().position(|&byte| byte == 0).unwrap_or(0)];
            if text.is_empty() || len + text.len() + 1 >= buffer.len() {
                break;
            }
            buffer[len..len + text.len()].copy_from_slice(text);
            len += text.len();
            self.entries[self.next][0] = 0;

            if len + SEPARATOR.len() + 1 >= buffer.len() {
                break;
            }
            buffer[len..len + SEPARATOR.len()].copy_from_slice(SEPARATOR);
            len += SEPARATOR.len();
        }
        buffer[len] = 0;

        *self = Self::new(self.seconds);
        len + 1
    }

    const fn last(&self) -> usize {
        (self.next + ENTRY_COUNT - 1) % ENTRY_COUNT
    }
}

impl fmt::Debug for Logger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Logger").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_entry_first() {
        let mut logger = Logger::new(|| 77);
        assert!(logger.is_empty());
        logger.push(format_args!("one"));
        logger.push(format_args!("two"));
        logger.push_time();
        assert!(!logger.is_empty());

        let mut buffer = [0xFF; 32];
        let size = logger.take(&mut buffer);
        assert_eq!(&buffer[..size], b"77, two, one, \0");
        assert!(logger.is_empty());
    }

    #[test]
    fn old_and_long_entries() {
        let mut logger = Logger::new(|| 0);
        for i in 0..20 {
            logger.push(format_args!("{i}{:040}", 0));
        }
        let mut buffer = [0; 0x300];
        let size = logger.take(&mut buffer);
        let text = core::str::from_utf8(&buffer[..size - 1]).unwrap();
        // Every entry keeps 31 characters.
        assert_eq!(text.len(), 16 * 33);
        assert!(text.starts_with("190"));
        assert!(text.ends_with(", 4000000000000000000000000000000, "));
    }

    #[test]
    fn small_buffer() {
        let mut logger = Logger::new(|| 0);
        logger.push(format_args!("dropped"));
        logger.push(format_args!("kept"));
        let mut buffer = [0xFF; 8];
        assert_eq!(logger.take(&mut buffer), 7);
        assert_eq!(&buffer[..7], b"kept, \0");

        logger.push(format_args!("too long"));
        assert_eq!(logger.take(&mut buffer), 1);
        assert_eq!(buffer[0], 0);
        assert!(logger.is_empty());
    }
}
