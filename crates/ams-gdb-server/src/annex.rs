// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Long texts that the debugger fetches in pieces.

use crate::text::Text;

const ANNEX_SIZE: usize = 0x1_0000;

/// What an [`Annex`] has.
#[doc(alias = "AnnexBufferContents")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contents {
    Nothing,
    Processes,
    Threads,
    Libraries,
    /// The output of a `monitor` command.
    Console,
}

/// The last text that was made for the debugger. The next pieces come from it, even if the program
/// has changed.
#[derive(Debug)]
pub struct Annex {
    contents: Contents,
    text: [u8; ANNEX_SIZE],
    size: usize,
}

impl Annex {
    pub const fn new() -> Self {
        Self {
            contents: Contents::Nothing,
            text: [0; ANNEX_SIZE],
            size: 0,
        }
    }

    /// Makes a new text with at most `size` bytes.
    pub fn write(&mut self, contents: Contents, size: usize, write: impl FnOnce(&mut Text<'_>)) {
        let mut text = Text::new(&mut self.text[..size]);
        write(&mut text);
        self.size = text.len();
        self.contents = contents;
    }

    /// Returns the text, which `write` makes at the start of a transfer.
    #[doc(alias = "GetAnnexBufferContents")]
    pub fn for_transfer(
        &mut self,
        contents: Contents,
        piece: Piece,
        write: impl FnOnce(&mut Text<'_>),
    ) -> &[u8] {
        if piece.offset == 0 || self.contents != contents {
            self.write(contents, ANNEX_SIZE, write);
        }
        self.text()
    }

    pub fn text(&self) -> &[u8] {
        &self.text[..self.size]
    }
}

/// The part of a text that the debugger wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub offset: usize,
    pub size: usize,
}

impl Piece {
    /// Copies the part to a reply, and tells whether there is more behind it.
    pub fn send(self, text: &[u8], reply: &mut Text<'_>) {
        let rest = text.get(self.offset..).unwrap_or_default();
        let mut room = reply.room().saturating_sub(1);
        let fitting = rest.iter().take(self.size).take_while(|byte| {
            let size = if is_special(**byte) { 2 } else { 1 };
            let fits = room >= size;
            room = room.saturating_sub(size);
            fits
        });
        let size = fitting.count();
        reply.push(if size < rest.len() { b"m" } else { b"l" });
        for byte in &rest[..size] {
            match is_special(*byte) {
                true => reply.push(&[b'}', byte ^ 0x20]),
                false => reply.push(&[*byte]),
            }
        }
    }
}

/// Returns whether a byte means something else in a packet.
fn is_special(byte: u8) -> bool {
    matches!(byte, b'#' | b'$' | b'}' | b'*')
}

/// Writes a name from the program into a document. Characters that a document cannot have become
/// question marks.
pub fn push_name(text: &mut Text<'_>, name: &[u8]) {
    for chunk in name.utf8_chunks() {
        for character in chunk.valid().chars() {
            match character {
                '<' => text.push(b"&lt;"),
                '>' => text.push(b"&gt;"),
                '&' => text.push(b"&amp;"),
                '"' => text.push(b"&quot;"),
                character if character.is_control() => text.push(b"?"),
                character => text.print(format_args!("{character}")),
            }
        }
        if !chunk.invalid().is_empty() {
            text.push(b"?");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::string::String;

    use super::*;

    fn send(text: &[u8], offset: usize, size: usize, room: usize) -> String {
        let mut buffer = [0; 0x20];
        let mut reply = Text::new(&mut buffer[..room]);
        Piece { offset, size }.send(text, &mut reply);
        String::from_utf8(reply.as_bytes().to_vec()).unwrap()
    }

    #[test]
    fn pieces_tell_if_there_is_more() {
        assert_eq!(send(b"abcdef", 0, 4, 0x20), "mabcd");
        assert_eq!(send(b"abcdef", 4, 4, 0x20), "lef");
        assert_eq!(send(b"abcdef", 2, 4, 0x20), "lcdef");
        assert_eq!(send(b"abcdef", 6, 4, 0x20), "l");
        assert_eq!(send(b"abcdef", 7, 4, 0x20), "l");
        assert_eq!(send(b"abcdef", 0, 0x100, 4), "mabc");
        assert_eq!(send(b"a*c", 0, 3, 0x20), "la}\nc");
        assert_eq!(send(b"a*c", 0, 3, 3), "ma");
    }

    #[test]
    fn names_fit_into_documents() {
        let mut buffer = [0; 0x40];
        let mut text = Text::new(&mut buffer);
        push_name(&mut text, b"<a&b>\"\x01\xFF\xC3\xA9");
        assert_eq!(text.as_bytes(), "&lt;a&amp;b&gt;&quot;??\u{E9}".as_bytes());
    }

    #[test]
    fn a_text_stays_until_the_next_transfer() {
        let mut annex = Annex::new();
        let start = Piece { offset: 0, size: 2 };
        let next = Piece { offset: 2, size: 2 };
        let mut get = |contents, piece, new: &[u8]| {
            let text = annex.for_transfer(contents, piece, |text| text.push(new));
            text.to_vec()
        };
        assert_eq!(get(Contents::Threads, start, b"one"), b"one");
        assert_eq!(get(Contents::Threads, next, b"two"), b"one");
        assert_eq!(get(Contents::Libraries, next, b"three"), b"three");
        assert_eq!(get(Contents::Libraries, start, b"four"), b"four");
    }
}
