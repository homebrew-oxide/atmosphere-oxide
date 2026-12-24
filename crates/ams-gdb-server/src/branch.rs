// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Where a 64-bit program continues after an instruction.

/// The addresses that can come next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Next {
    /// The instruction behind the current one, if the current one can fall through.
    pub following: Option<u64>,
    /// The target of a branch.
    pub target: Option<u64>,
}

impl Next {
    pub fn following(address: u64) -> Self {
        Self {
            following: Some(address.wrapping_add(4)),
            target: None,
        }
    }
}

/// Returns the signed number of instructions in some bits as a number of bytes.
fn offset(instruction: u32, lowest_bit: u32, bits: u32) -> u64 {
    let value = (instruction >> lowest_bit) << (32 - bits);
    (i64::from(value as i32 >> (32 - bits)) * 4) as u64
}

/// Decodes the instruction at an address. `register` returns a register by its number.
#[doc(alias = "GetBranchTarget")]
pub fn next(address: u64, instruction: u32, register: impl Fn(usize) -> Option<u64>) -> Next {
    let relative = |lowest_bit, bits| {
        let target = address.wrapping_add(offset(instruction, lowest_bit, bits));
        Some(target)
    };
    let Next { following, .. } = Next::following(address);
    let (following, target) = if instruction & 0x7C00_0000 == 0x1400_0000 {
        // b, bl
        (None, relative(0, 26))
    } else if instruction & 0x7E00_0000 == 0x3400_0000 {
        // cbz, cbnz
        (following, relative(5, 19))
    } else if instruction & 0x7E00_0000 == 0x3600_0000 {
        // tbz, tbnz
        (following, relative(5, 14))
    } else if instruction & 0xFF00_0010 == 0x5400_0000 {
        // b.cond, which is a plain branch with the condition "always"
        let is_always = instruction & 0xF == 0xE;
        (following.filter(|_| !is_always), relative(5, 19))
    } else if instruction & 0xFF8F_FC1F == 0xD60F_0000 {
        // br, blr, ret
        let is_call = instruction & 0x00F0_0000 == 0x0030_0000;
        let target = register((instruction >> 5 & 0x1F) as usize);
        (following.filter(|_| is_call), target)
    } else {
        (following, None)
    };
    // Both can be the same, and only one of them can get a breakpoint.
    let target = target.filter(|target| *target != 0 && Some(*target) != following);
    Next { following, target }
}

#[cfg(test)]
mod tests {
    const ADDRESS: u64 = 0x10_0000;

    fn next(instruction: u32) -> (Option<u64>, Option<u64>) {
        let next = super::next(ADDRESS, instruction, |register| {
            Some(0x1000 + register as u64)
        });
        (next.following, next.target)
    }

    #[test]
    fn branches_have_targets() {
        let following = Some(ADDRESS + 4);
        assert_eq!(next(0xD503_201F), (following, None), "nop");
        assert_eq!(next(0x1400_0002), (None, Some(ADDRESS + 8)), "b +8");
        assert_eq!(next(0x1400_0001), (None, following), "b +4");
        assert_eq!(next(0x97FF_FFFF), (None, Some(ADDRESS - 4)), "bl -4");
        assert_eq!(
            next(0xB400_0040),
            (following, Some(ADDRESS + 8)),
            "cbz x0, +8"
        );
        assert_eq!(
            next(0xB4FF_FFC0),
            (following, Some(ADDRESS - 8)),
            "cbz x0, -8"
        );
        assert_eq!(
            next(0x3700_0040),
            (following, Some(ADDRESS + 8)),
            "tbnz w0, #0, +8"
        );
        assert_eq!(
            next(0x3707_FFC0),
            (following, Some(ADDRESS - 8)),
            "tbnz w0, #0, -8"
        );
        assert_eq!(
            next(0x3703_FFE0),
            (following, Some(ADDRESS + 0x7FFC)),
            "tbnz, far"
        );
        assert_eq!(next(0x5400_0040), (following, Some(ADDRESS + 8)), "b.eq +8");
        assert_eq!(next(0x5400_004E), (None, Some(ADDRESS + 8)), "b.al +8");
        assert_eq!(next(0x5400_0020), (following, None), "b.eq +4");
        assert_eq!(next(0xD61F_0220), (None, Some(0x1011)), "br x17");
        assert_eq!(next(0xD63F_0220), (following, Some(0x1011)), "blr x17");
        assert_eq!(next(0xD65F_03C0), (None, Some(0x101E)), "ret");
    }
}
