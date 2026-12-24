// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

/// Collects bytes in a buffer and drops what does not fit.
#[derive(Debug)]
pub struct Text<'a> {
    buffer: &'a mut [u8],
    len: usize,
}

impl<'a> Text<'a> {
    pub fn new(buffer: &'a mut [u8]) -> Self {
        Self { buffer, len: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn room(&self) -> usize {
        self.buffer.len() - self.len
    }

    #[cfg(test)]
    pub fn as_bytes(&self) -> &[u8] {
        &self.buffer[..self.len]
    }

    pub fn push(&mut self, bytes: &[u8]) {
        let count = bytes.len().min(self.room());
        self.buffer[self.len..][..count].copy_from_slice(&bytes[..count]);
        self.len += count;
    }

    /// Writes two digits for each byte, as long as there is room for both.
    #[doc(alias = "MemoryToHex")]
    pub fn push_hex(&mut self, bytes: &[u8]) {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let free = self.buffer[self.len..].as_chunks_mut().0;
        let count = bytes.len().min(free.len());
        for (digits, byte) in free.iter_mut().zip(bytes) {
            *digits = [byte >> 4, byte & 0xF].map(|digit| DIGITS[usize::from(digit)]);
        }
        self.len += 2 * count;
    }

    #[doc(alias = "AppendReplyFormat")]
    pub fn print(&mut self, arguments: fmt::Arguments<'_>) {
        // Only a broken `Display` can fail.
        let _ = fmt::write(self, arguments);
    }
}

impl fmt::Write for Text<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push(text.as_bytes());
        Ok(())
    }
}

#[doc(alias = "DecodeHex")]
pub fn hex_digit(character: u8) -> Option<u8> {
    let digit = char::from(character).to_digit(16)?;
    Some(digit as u8)
}

/// Returns the number at the start of a text. It is zero if there is none.
#[doc(alias = "DecodeHex")]
pub fn leading_number(text: &[u8]) -> u64 {
    let digits = text.iter().map_while(|character| hex_digit(*character));
    digits.fold(0, |number, digit| number << 4 | u64::from(digit))
}

/// Decodes two digits for each byte. Returns whether there were enough of them.
pub fn decode_hex(text: &[u8], bytes: &mut [u8]) -> bool {
    let pairs = text.as_chunks().0;
    let decoded = bytes
        .iter_mut()
        .zip(pairs)
        .map_while(|(byte, [high, low])| {
            *byte = hex_digit(*high)? << 4 | hex_digit(*low)?;
            Some(())
        });
    decoded.count() == bytes.len()
}

/// Decodes two characters for each byte. Those that are no digits count as `F`. Returns whether
/// there were enough of them.
#[doc(alias = "HexToMemory")]
pub fn decode_memory(text: &[u8], bytes: &mut [u8]) -> bool {
    for (byte, digits) in bytes.iter_mut().zip(text.as_chunks().0) {
        let [high, low] = digits.map(|character| hex_digit(character).unwrap_or(0xF));
        *byte = high << 4 | low;
    }
    text.len() / 2 >= bytes.len()
}

/// Returns the part of a text before the first zero.
pub fn until_zero(text: &[u8]) -> &[u8] {
    text.split(|character| *character == 0)
        .next()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_end_at_the_first_other_character() {
        assert_eq!(leading_number(b"12aBg4"), 0x12AB);
        assert_eq!(leading_number(b"x"), 0);
        assert_eq!(leading_number(b"1ffffffffffffffff"), u64::MAX);
    }

    #[test]
    fn bytes_need_two_digits() {
        let mut bytes = [0; 2];
        assert!(decode_hex(b"12aB", &mut bytes));
        assert_eq!(bytes, [0x12, 0xAB]);
        assert!(!decode_hex(b"12a", &mut bytes));
        assert!(!decode_hex(b"12x3", &mut bytes));
        assert!(decode_hex(b"", &mut []));
    }

    #[test]
    fn memory_takes_any_character() {
        let mut bytes = [0; 3];
        assert!(decode_memory(b"1aB2x3-", &mut bytes));
        assert_eq!(bytes, [0x1A, 0xB2, 0xF3]);
        assert!(!decode_memory(b"1aB2x", &mut bytes));
    }

    #[test]
    fn text_does_not_overflow() {
        let mut buffer = [0; 5];
        let mut text = Text::new(&mut buffer);
        text.push_hex(&[1, 0xAB, 3]);
        assert_eq!(text.as_bytes(), b"01ab");
        text.print(format_args!("{:x}", 0x123));
        assert_eq!(text.as_bytes(), b"01ab1");
        assert_eq!(text.room(), 0);
    }
}
