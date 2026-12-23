// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

/// The arguments in a command line.
///
/// Arguments are separated by white space. One that starts with a quote goes on until the next quote.
#[derive(Clone)]
pub struct Arguments<'a>(&'a [u8]);

impl<'a> Arguments<'a> {
    pub const fn new(command_line: &'a [u8]) -> Self {
        Self(command_line)
    }
}

fn is_space(byte: &u8) -> bool {
    byte.is_ascii_whitespace() || *byte == b'\x0B'
}

impl<'a> Iterator for Arguments<'a> {
    type Item = &'a [u8];

    #[doc(alias = "MakeArgv")]
    fn next(&mut self) -> Option<&'a [u8]> {
        let start = self.0.iter().position(|byte| !is_space(byte))?;
        let rest = &self.0[start..];
        let (argument, rest) = if let [b'"', rest @ ..] = rest {
            let end = rest.iter().position(|&byte| byte == b'"');
            let end = end.unwrap_or(rest.len());
            (&rest[..end], rest.get(end + 1..).unwrap_or_default())
        } else {
            rest.split_at(rest.iter().position(is_space).unwrap_or(rest.len()))
        };
        self.0 = rest;
        Some(argument)
    }
}

impl fmt::Debug for Arguments<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let arguments = self.clone().map(|argument| argument.escape_ascii());
        f.debug_list()
            .entries(arguments.map(DisplayAsDebug))
            .finish()
    }
}

struct DisplayAsDebug<T>(T);

impl<T: fmt::Display> fmt::Debug for DisplayAsDebug<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{}\"", self.0)
    }
}

/// Returns the arguments that the loader passed to the program.
#[cfg(target_os = "horizon")]
#[doc(alias("GetHostArgc", "GetHostArgv"))]
#[allow(unsafe_code)]
pub fn arguments() -> Arguments<'static> {
    use ams_svc::MemoryPermission;
    use ams_svc_user::query_memory;

    /// The start of the page with the arguments.
    #[repr(C)]
    struct ProgramArguments {
        allocated_size: u32,
        arguments_size: u32,
        reserved: [u8; 0x18],
    }

    let header = nx_sys::start::argument_data().cast::<ProgramArguments>();
    let is_present = query_memory(header.addr())
        .is_ok_and(|(info, _)| info.permission == MemoryPermission::READ_WRITE);
    if !is_present {
        return Arguments::new(&[]);
    }
    // SAFETY: the loader maps this page only for the arguments and starts it with the header.
    let size = unsafe { (*header).arguments_size };
    let command_line = header.wrapping_add(1).cast::<u8>();
    // SAFETY: the header has the size of the text, and nothing writes to it.
    Arguments::new(unsafe { core::slice::from_raw_parts(command_line, size as usize) })
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec::Vec;

    use super::*;

    fn split(command_line: &[u8]) -> Vec<&[u8]> {
        Arguments::new(command_line).collect()
    }

    #[test]
    fn splits_at_white_space() {
        assert_eq!(split(b" a\t bc\x0B\r\nd "), [&b"a"[..], b"bc", b"d"]);
        assert!(split(b"").is_empty());
        assert!(split(b" \n").is_empty());
    }

    #[test]
    fn quotes_keep_white_space() {
        assert_eq!(split(b"\"a b\"c \"\" d"), [&b"a b"[..], b"c", b"", b"d"]);
        // A quote in the middle has no meaning.
        assert_eq!(split(b"a\"b c\""), [&b"a\"b"[..], b"c\""]);
        assert_eq!(split(b"\"a b"), [b"a b"]);
        assert_eq!(split(b"\""), [b""]);
    }
}
