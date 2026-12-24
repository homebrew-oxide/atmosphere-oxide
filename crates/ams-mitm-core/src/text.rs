// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// Returns the number at the start of a text, like `strtoul` does.
///
/// White space and a sign can be in front of it. The base is 16 after `0x`, 8 after `0` and
/// otherwise 10, unless it is given. Text without a number is 0, and a number that is too large is
/// the largest one.
pub(crate) fn parse_number(text: &[u8], base: Option<u32>) -> u64 {
    let is_space = |byte: &u8| byte.is_ascii_whitespace() || *byte == 0x0B;
    let start = text.iter().position(|byte| !is_space(byte));
    let text = &text[start.unwrap_or(text.len())..];
    let (is_negative, text) = match text {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        _ => (false, text),
    };
    let has_prefix = matches!(text, [b'0', b'x' | b'X', digit, ..] if digit.is_ascii_hexdigit());
    let base = base.unwrap_or(match text {
        _ if has_prefix => 16,
        [b'0', ..] => 8,
        _ => 10,
    });
    let digits = if has_prefix && base == 16 {
        &text[2..]
    } else {
        text
    };

    let mut value = Some(0_u64);
    for digit in digits
        .iter()
        .map_while(|&byte| char::from(byte).to_digit(base))
    {
        value = value
            .and_then(|value| value.checked_mul(base.into()))
            .and_then(|value| value.checked_add(digit.into()));
    }
    match value {
        Some(value) if is_negative => value.wrapping_neg(),
        Some(value) => value,
        None => u64::MAX,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numbers_like_the_c_library() {
        let cases: [(&[u8], u64); 14] = [
            (b"0x1", 1),
            (b"0XfFz", 0xFF),
            (b" \t\x0B42 ", 42),
            (b"010", 8),
            (b"08", 0),
            (b"0x", 0),
            (b"", 0),
            (b"text", 0),
            (b"-1", u64::MAX),
            (b"+7", 7),
            (b"18446744073709551615", u64::MAX),
            (b"18446744073709551616", u64::MAX),
            (b"-18446744073709551616", u64::MAX),
            (b"0x8600000", 0x860_0000),
        ];
        for (text, value) in cases {
            assert_eq!(parse_number(text, None), value, "{}", text.escape_ascii());
        }
        assert_eq!(
            parse_number(b"0011223344556677", Some(16)),
            0x11_2233_4455_6677
        );
        assert_eq!(parse_number(b"0x12", Some(16)), 0x12);
    }
}
