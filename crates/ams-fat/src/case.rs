// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The simple upper case mapping of Unicode 18.0.0 for characters with 16 bits
//! outside of ASCII.

/// The major version of Unicode that the table is from.
#[cfg(test)]
const UNICODE_VERSION: u8 = 18;

/// Characters whose upper case is at the same distance.
#[derive(Clone, Copy)]
struct Run {
    first: u16,
    count: u8,
    step: u8,
    /// Added with wrapping.
    delta: u16,
}

const fn run(first: u16, count: u8, step: u8, delta: i32) -> Run {
    Run {
        first,
        count,
        step,
        delta: delta as u16,
    }
}

/// Sorted by the first character. Runs do not overlap in what they map.
#[rustfmt::skip]
static RUNS: [Run; 194] = [
    run(0x00B5, 1, 1, 743), run(0x00E0, 23, 1, -32), run(0x00F8, 7, 1, -32), run(0x00FF, 1, 1, 121),
    run(0x0101, 24, 2, -1), run(0x0131, 1, 1, -232), run(0x0133, 3, 2, -1), run(0x013A, 8, 2, -1),
    run(0x014B, 23, 2, -1), run(0x017A, 3, 2, -1), run(0x017F, 1, 1, -300), run(0x0180, 1, 1, 195),
    run(0x0183, 2, 2, -1), run(0x0188, 1, 1, -1), run(0x018C, 1, 1, -1), run(0x0192, 1, 1, -1),
    run(0x0195, 1, 1, 97), run(0x0199, 1, 1, -1), run(0x019A, 1, 1, 163), run(0x019B, 1, 1, 42561),
    run(0x019E, 1, 1, 130), run(0x01A1, 3, 2, -1), run(0x01A8, 1, 1, -1), run(0x01AD, 1, 1, -1),
    run(0x01B0, 1, 1, -1), run(0x01B4, 2, 2, -1), run(0x01B9, 1, 1, -1), run(0x01BD, 1, 1, -1),
    run(0x01BF, 1, 1, 56), run(0x01C5, 1, 1, -1), run(0x01C6, 1, 1, -2), run(0x01C8, 1, 1, -1),
    run(0x01C9, 1, 1, -2), run(0x01CB, 1, 1, -1), run(0x01CC, 1, 1, -2), run(0x01CE, 8, 2, -1),
    run(0x01DD, 1, 1, -79), run(0x01DF, 9, 2, -1), run(0x01F2, 1, 1, -1), run(0x01F3, 1, 1, -2),
    run(0x01F5, 1, 1, -1), run(0x01F9, 20, 2, -1), run(0x0223, 9, 2, -1), run(0x023C, 1, 1, -1),
    run(0x023F, 2, 1, 10815), run(0x0242, 1, 1, -1), run(0x0247, 5, 2, -1),
    run(0x0250, 1, 1, 10783), run(0x0251, 1, 1, 10780), run(0x0252, 1, 1, 10782),
    run(0x0253, 1, 1, -210), run(0x0254, 1, 1, -206), run(0x0256, 2, 1, -205),
    run(0x0259, 1, 1, -202), run(0x025B, 1, 1, -203), run(0x025C, 1, 1, 42319),
    run(0x0260, 1, 1, -205), run(0x0261, 1, 1, 42315), run(0x0263, 1, 1, -207),
    run(0x0264, 1, 1, 42343), run(0x0265, 1, 1, 42280), run(0x0266, 1, 1, 42308),
    run(0x0268, 1, 1, -209), run(0x0269, 1, 1, -211), run(0x026A, 1, 1, 42308),
    run(0x026B, 1, 1, 10743), run(0x026C, 1, 1, 42305), run(0x026F, 1, 1, -211),
    run(0x0271, 1, 1, 10749), run(0x0272, 1, 1, -213), run(0x0275, 1, 1, -214),
    run(0x0277, 1, 1, 42342), run(0x027C, 1, 1, 42342), run(0x027D, 1, 1, 10727),
    run(0x0280, 1, 1, -218), run(0x0282, 1, 1, 42307), run(0x0283, 1, 1, -218),
    run(0x0287, 1, 1, 42282), run(0x0288, 1, 1, -218), run(0x0289, 1, 1, -69),
    run(0x028A, 2, 1, -217), run(0x028C, 1, 1, -71), run(0x0292, 1, 1, -219),
    run(0x029D, 1, 1, 42261), run(0x029E, 1, 1, 42258), run(0x0345, 1, 1, 84),
    run(0x0371, 2, 2, -1), run(0x0377, 1, 1, -1), run(0x037B, 3, 1, 130), run(0x03AC, 1, 1, -38),
    run(0x03AD, 3, 1, -37), run(0x03B1, 17, 1, -32), run(0x03C2, 1, 1, -31), run(0x03C3, 9, 1, -32),
    run(0x03CC, 1, 1, -64), run(0x03CD, 2, 1, -63), run(0x03D0, 1, 1, -62), run(0x03D1, 1, 1, -57),
    run(0x03D5, 1, 1, -47), run(0x03D6, 1, 1, -54), run(0x03D7, 1, 1, -8), run(0x03D9, 12, 2, -1),
    run(0x03F0, 1, 1, -86), run(0x03F1, 1, 1, -80), run(0x03F2, 1, 1, 7), run(0x03F3, 1, 1, -116),
    run(0x03F5, 1, 1, -96), run(0x03F8, 1, 1, -1), run(0x03FB, 1, 1, -1), run(0x0430, 32, 1, -32),
    run(0x0450, 16, 1, -80), run(0x0461, 17, 2, -1), run(0x048B, 27, 2, -1), run(0x04C2, 7, 2, -1),
    run(0x04CF, 1, 1, -15), run(0x04D1, 48, 2, -1), run(0x0561, 38, 1, -48),
    run(0x10D0, 43, 1, 3008), run(0x10FD, 3, 1, 3008), run(0x13F8, 6, 1, -8),
    run(0x1C80, 1, 1, -6254), run(0x1C81, 1, 1, -6253), run(0x1C82, 1, 1, -6244),
    run(0x1C83, 2, 1, -6242), run(0x1C85, 1, 1, -6243), run(0x1C86, 1, 1, -6236),
    run(0x1C87, 1, 1, -6181), run(0x1C88, 1, 1, 35266), run(0x1C8A, 1, 1, -1),
    run(0x1D79, 1, 1, 35332), run(0x1D7D, 1, 1, 3814), run(0x1D8E, 1, 1, 35384),
    run(0x1E01, 75, 2, -1), run(0x1E9B, 1, 1, -59), run(0x1EA1, 48, 2, -1), run(0x1F00, 8, 1, 8),
    run(0x1F10, 6, 1, 8), run(0x1F20, 8, 1, 8), run(0x1F30, 8, 1, 8), run(0x1F40, 6, 1, 8),
    run(0x1F51, 4, 2, 8), run(0x1F60, 8, 1, 8), run(0x1F70, 2, 1, 74), run(0x1F72, 4, 1, 86),
    run(0x1F76, 2, 1, 100), run(0x1F78, 2, 1, 128), run(0x1F7A, 2, 1, 112), run(0x1F7C, 2, 1, 126),
    run(0x1F80, 8, 1, 8), run(0x1F90, 8, 1, 8), run(0x1FA0, 8, 1, 8), run(0x1FB0, 2, 1, 8),
    run(0x1FB3, 1, 1, 9), run(0x1FBE, 1, 1, -7205), run(0x1FC3, 1, 1, 9), run(0x1FD0, 2, 1, 8),
    run(0x1FE0, 2, 1, 8), run(0x1FE5, 1, 1, 7), run(0x1FF3, 1, 1, 9), run(0x214E, 1, 1, -28),
    run(0x2170, 16, 1, -16), run(0x2184, 1, 1, -1), run(0x24D0, 26, 1, -26),
    run(0x2C30, 48, 1, -48), run(0x2C61, 1, 1, -1), run(0x2C65, 1, 1, -10795),
    run(0x2C66, 1, 1, -10792), run(0x2C68, 3, 2, -1), run(0x2C73, 1, 1, -1), run(0x2C76, 1, 1, -1),
    run(0x2C81, 50, 2, -1), run(0x2CEC, 2, 2, -1), run(0x2CF3, 1, 1, -1), run(0x2D00, 38, 1, -7264),
    run(0x2D27, 1, 1, -7264), run(0x2D2D, 1, 1, -7264), run(0xA641, 23, 2, -1),
    run(0xA681, 14, 2, -1), run(0xA723, 7, 2, -1), run(0xA733, 31, 2, -1), run(0xA77A, 2, 2, -1),
    run(0xA77F, 5, 2, -1), run(0xA78C, 1, 1, -1), run(0xA791, 2, 2, -1), run(0xA794, 1, 1, 48),
    run(0xA797, 10, 2, -1), run(0xA7B5, 8, 2, -1), run(0xA7C8, 2, 2, -1), run(0xA7CD, 8, 2, -1),
    run(0xA7F6, 1, 1, -1), run(0xAB4B, 2, 1, 33), run(0xAB53, 1, 1, -928),
    run(0xAB70, 80, 1, -38864), run(0xFF41, 26, 1, -32),
];

/// Returns the upper case of a UTF-16 code unit.
pub fn to_upper(unit: u16) -> u16 {
    if let Ok(byte) = u8::try_from(unit)
        && byte.is_ascii()
    {
        return byte.to_ascii_uppercase().into();
    }

    let next = RUNS.partition_point(|run| run.first <= unit);
    let Some(run) = next.checked_sub(1).map(|index| RUNS[index]) else {
        return unit;
    };
    let distance = unit - run.first;
    let step = u16::from(run.step);
    if distance.is_multiple_of(step) && distance / step < u16::from(run.count) {
        unit.wrapping_add(run.delta)
    } else {
        unit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The simple mapping differs from the full one of the standard library for
    /// characters whose upper case has several characters.
    #[test]
    fn mapping_matches_the_standard_library() {
        for unit in 0..=u16::MAX {
            let Some(character) = char::from_u32(unit.into()) else {
                assert_eq!(to_upper(unit), unit);
                continue;
            };
            let mut upper = character.to_uppercase();
            let expected = match (upper.next(), upper.next()) {
                // Later versions only add letters.
                (Some(_), None)
                    if char::UNICODE_VERSION.0 > UNICODE_VERSION && to_upper(unit) == unit =>
                {
                    continue;
                }
                (Some(single), None) => u16::try_from(u32::from(single)).unwrap_or(unit),
                _ => {
                    // These have a title case letter instead, or no mapping.
                    let mapped = to_upper(unit);
                    if mapped != unit {
                        let mapped = char::from_u32(mapped.into()).unwrap();
                        assert!(mapped.to_lowercase().eq([character]), "{unit:#x}");
                    }
                    continue;
                }
            };
            assert_eq!(to_upper(unit), expected, "{unit:#x}");
        }
    }

    #[test]
    fn mapping_covers_every_kind_of_run() {
        assert_eq!(to_upper(u16::from(b'z')), u16::from(b'Z'));
        assert_eq!(to_upper(0xE4), 0xC4);
        assert_eq!(to_upper(0xF7), 0xF7);
        assert_eq!(to_upper(0xFF), 0x178);
        assert_eq!(to_upper(0x101), 0x100);
        assert_eq!(to_upper(0x100), 0x100);
        assert_eq!(to_upper(0x1F80), 0x1F88);
        assert_eq!(to_upper(0xFF5A), 0xFF3A);
        assert_eq!(to_upper(0xFFFF), 0xFFFF);
    }
}
