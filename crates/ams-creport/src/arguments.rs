// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// What the kernel or the process manager wants to know about a crash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arguments {
    pub process_id: u64,
    pub has_extra_info: bool,
    pub is_screenshot_enabled: bool,
    /// \[11.0.0+\] A debugger can attach later, so the process must stay.
    pub is_jit_debug_enabled: bool,
}

impl Arguments {
    /// Returns nothing if there are not enough arguments.
    pub fn parse<'a>(arguments: impl IntoIterator<Item = &'a [u8]>) -> Option<Self> {
        let mut arguments = arguments.into_iter();
        let process_id = parse_process_id(arguments.next()?);
        let has_extra_info = is_set(arguments.next()?);
        Some(Self {
            process_id,
            has_extra_info,
            is_screenshot_enabled: arguments.next().is_some_and(is_set),
            is_jit_debug_enabled: arguments.next().is_some_and(is_set),
        })
    }
}

fn is_set(argument: &[u8]) -> bool {
    argument.first() == Some(&b'1')
}

/// Reads up to 20 digits, like the official program.
#[doc(alias = "ParseProcessIdArgument")]
fn parse_process_id(argument: &[u8]) -> u64 {
    let digits = argument.iter().take(20);
    digits
        .take_while(|byte| byte.is_ascii_digit())
        .fold(0, |id: u64, digit| {
            id.wrapping_mul(10).wrapping_add(u64::from(digit - b'0'))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_ids_are_decimal() {
        assert_eq!(parse_process_id(b""), 0);
        assert_eq!(parse_process_id(b"134"), 134);
        assert_eq!(parse_process_id(b"13x4"), 13);
        assert_eq!(parse_process_id(b"-1"), 0);
        assert_eq!(parse_process_id(b"18446744073709551615"), u64::MAX);
        // One more is too large, and digits after the 20th do not count.
        assert_eq!(parse_process_id(b"184467440737095516167"), 0);
    }

    #[test]
    fn two_arguments_are_necessary() {
        let parse = |arguments: &[&'static [u8]]| Arguments::parse(arguments.iter().copied());
        assert_eq!(parse(&[]), None);
        assert_eq!(parse(&[b"134"]), None);
        let mut expected = Arguments {
            process_id: 134,
            has_extra_info: false,
            is_screenshot_enabled: false,
            is_jit_debug_enabled: false,
        };
        assert_eq!(parse(&[b"134", b"0"]), Some(expected));
        expected.has_extra_info = true;
        assert_eq!(parse(&[b"134", b"1", b""]), Some(expected));
        expected.is_jit_debug_enabled = true;
        assert_eq!(parse(&[b"134", b"1", b"0", b"1"]), Some(expected));
        expected.is_screenshot_enabled = true;
        assert_eq!(parse(&[b"134", b"1", b"1", b"1", b"0"]), Some(expected));
    }
}
