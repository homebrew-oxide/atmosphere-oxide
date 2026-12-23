// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

use core::fmt;

use crate::{FsOffsets, FsVersion, PathReference};

/// Every hook, the loader, the abort and two for each of up to five paths.
pub const MAX_PATCHES: usize = 7 + 2 * 5;

pub const NOP: u32 = 0xD503_201F;

/// A new instruction and its place, counted from the start of the code.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Patch {
    pub offset: u32,
    pub instruction: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchError {
    /// An offset is outside of the code or not aligned.
    OutsideOfCode { offset: u32 },
    /// The code is not what the offset table describes.
    UnexpectedInstruction { offset: u32, instruction: u32 },
    /// The target is too far away for the instruction.
    OutOfReach { offset: u32 },
}

impl fmt::Display for PatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutsideOfCode { offset } => write!(f, "{offset:#x} is outside of the code"),
            Self::UnexpectedInstruction {
                offset,
                instruction,
            } => write!(
                f,
                "unexpected instruction {instruction:#010x} at {offset:#x}"
            ),
            Self::OutOfReach { offset } => write!(f, "the target of {offset:#x} is too far away"),
        }
    }
}

impl core::error::Error for PatchError {}

/// The addresses of the replacements.
#[derive(Clone, Copy, Debug)]
pub struct HookAddresses {
    pub read: u64,
    pub write: u64,
    pub controller_open: u64,
    pub controller_close: u64,
    pub set_min_v_clock_rate: u64,
    /// The name of the folder, or in 1.0.0 the path of the album.
    pub nintendo_path: u64,
    /// The path of the contents in 1.0.0.
    pub contents_path: u64,
}

/// All changes of the code of the file system process.
///
/// Creating the plan checks everything, so that no half of it gets applied.
#[derive(Clone, Copy, Debug)]
pub struct PatchPlan {
    patches: [Patch; MAX_PATCHES],
    len: usize,
}

impl PatchPlan {
    /// `code` are the instructions of the process and `address` is where they
    /// run.
    #[doc(alias = "setup_hooks")]
    #[doc(alias = "write_nops")]
    #[doc(alias = "setup_nintendo_paths")]
    pub fn new(
        code: &[u32],
        address: u64,
        version: FsVersion,
        hooks: &HookAddresses,
    ) -> Result<Self, PatchError> {
        let offsets = FsOffsets::new(version);
        let code = Code { code, address };
        for function in [
            offsets.sdmmc_accessor_gc,
            offsets.sdmmc_accessor_sd,
            offsets.sdmmc_accessor_nand,
            offsets.lock_mutex,
            offsets.unlock_mutex,
        ] {
            code.instruction(function)?;
        }

        let mut plan = Self {
            patches: [Patch::default(); MAX_PATCHES],
            len: 0,
        };
        let rtld_destination = code
            .address_of(offsets.rtld)
            .wrapping_add_signed(offsets.rtld_destination.into());
        plan.push(code.branch(offsets.rtld, rtld_destination)?);
        plan.push(code.branch(offsets.sdmmc_wrapper_read, hooks.read)?);
        plan.push(code.branch(offsets.sdmmc_wrapper_write, hooks.write)?);
        if let Some(offset) = offsets.sdmmc_accessor_controller_open {
            plan.push(code.branch(offset.get(), hooks.controller_open)?);
        }
        plan.push(code.branch(
            offsets.sdmmc_accessor_controller_close,
            hooks.controller_close,
        )?);
        // The regulator is already on, which the original treats as an error.
        if let Some(offset) = offsets.clkrst_set_min_v_clock_rate {
            plan.push(code.branch(offset.get(), hooks.set_min_v_clock_rate)?);
        }
        if let Some(offset) = offsets.sd_das_init {
            code.instruction(offset.get())?;
            plan.push(Patch {
                offset: offset.get(),
                instruction: NOP,
            });
        }

        for (i, reference) in offsets.nintendo_paths.iter().enumerate() {
            let target = if version == FsVersion::V1_0_0 && i == 1 {
                hooks.contents_path
            } else {
                hooks.nintendo_path
            };
            for patch in code.load_address(reference, target)? {
                plan.push(patch);
            }
        }
        Ok(plan)
    }

    fn push(&mut self, patch: Patch) {
        self.patches[self.len] = patch;
        self.len += 1;
    }

    pub fn patches(&self) -> &[Patch] {
        &self.patches[..self.len]
    }
}

struct Code<'a> {
    code: &'a [u32],
    address: u64,
}

impl Code<'_> {
    const fn address_of(&self, offset: u32) -> u64 {
        self.address.wrapping_add(offset as u64)
    }

    /// Returns the instruction, which cannot be the padding between functions.
    fn instruction(&self, offset: u32) -> Result<u32, PatchError> {
        let instruction = offset
            .is_multiple_of(4)
            .then(|| self.code.get(offset as usize / 4))
            .flatten()
            .ok_or(PatchError::OutsideOfCode { offset })?;
        if *instruction == 0 {
            return Err(PatchError::UnexpectedInstruction {
                offset,
                instruction: 0,
            });
        }
        Ok(*instruction)
    }

    #[doc(alias = "hook_function")]
    #[doc(alias = "GENERATE_BRANCH")]
    fn branch(&self, offset: u32, target: u64) -> Result<Patch, PatchError> {
        self.instruction(offset)?;
        let distance = target.wrapping_sub(self.address_of(offset)).cast_signed();
        if distance % 4 != 0 || !(-(1 << 27)..1 << 27).contains(&distance) {
            return Err(PatchError::OutOfReach { offset });
        }
        Ok(Patch {
            offset,
            instruction: 0x1400_0000 | (distance >> 2) as u32 & 0x03FF_FFFF,
        })
    }

    /// Changes the address that an `adrp` and an `add` load. The registers stay
    /// the same.
    #[doc(alias = "write_adrp_add")]
    #[doc(alias = "GENERATE_ADRP")]
    #[doc(alias = "GENERATE_ADD")]
    fn load_address(
        &self,
        reference: &PathReference,
        target: u64,
    ) -> Result<[Patch; 2], PatchError> {
        let register = u32::from(reference.register);
        let adrp_offset = reference.adrp_offset;
        let add_offset = adrp_offset + u32::from(reference.add_rel_offset);

        let adrp = self.instruction(adrp_offset)?;
        if adrp & 0x9F00_001F != 0x9000_0000 | register {
            return Err(PatchError::UnexpectedInstruction {
                offset: adrp_offset,
                instruction: adrp,
            });
        }
        // An `add` of an immediate value to a 64-bit register, without a shift.
        let add = self.instruction(add_offset)?;
        if add & 0xFFC0_03E0 != 0x9100_0000 | register << 5 {
            return Err(PatchError::UnexpectedInstruction {
                offset: add_offset,
                instruction: add,
            });
        }

        let pages = (target >> 12)
            .wrapping_sub(self.address_of(adrp_offset) >> 12)
            .cast_signed();
        if !(-(1 << 20)..1 << 20).contains(&pages) {
            return Err(PatchError::OutOfReach {
                offset: adrp_offset,
            });
        }
        let pages = pages as u32;
        Ok([
            Patch {
                offset: adrp_offset,
                instruction: 0x9000_0000
                    | (pages & 3) << 29
                    | (pages >> 2 & 0x7_FFFF) << 5
                    | register,
            },
            Patch {
                offset: add_offset,
                instruction: add & !(0xFFF << 10) | (target as u32 & 0xFFF) << 10,
            },
        ])
    }
}

#[cfg(test)]
mod tests {
    use std::vec;
    use std::vec::Vec;

    use super::*;

    const ADDRESS: u64 = 0x71_0000_0000;
    const HOOKS: HookAddresses = HookAddresses {
        read: ADDRESS - 0x4_0000,
        write: ADDRESS - 0x4_0004,
        controller_open: ADDRESS - 0x4_0008,
        controller_close: ADDRESS - 0x4_000C,
        set_min_v_clock_rate: ADDRESS - 0x4_0010,
        nintendo_path: ADDRESS - 0x1_2345,
        contents_path: ADDRESS - 0x1_1234,
    };

    /// Returns code with everything that the table for the version expects.
    fn code(version: FsVersion) -> Vec<u32> {
        // `ret` everywhere else.
        let mut code = vec![0xD65F_03C0; 0x8_0000];
        for path in FsOffsets::new(version).nintendo_paths {
            let register = u32::from(path.register);
            let adrp = path.adrp_offset as usize;
            code[adrp / 4] = 0xB000_1230 & !0x1F | register;
            code[(adrp + usize::from(path.add_rel_offset)) / 4] =
                0x9100_0000 | 0x123 << 10 | register << 5 | register;
        }
        code
    }

    /// Returns the target of a branch.
    fn branch_target(address: u64, instruction: u32) -> u64 {
        assert_eq!(instruction >> 26, 0b000101);
        address.wrapping_add_signed(i64::from((instruction << 6).cast_signed() >> 6) * 4)
    }

    /// Returns the address that a pair of `adrp` and `add` loads.
    fn loaded_address(address: u64, adrp: u32, add: u32) -> u64 {
        let high = i64::from((adrp << 8).cast_signed() >> 13);
        let pages = high << 2 | i64::from(adrp >> 29 & 3);
        (address & !0xFFF).wrapping_add_signed(pages << 12) + u64::from(add >> 10 & 0xFFF)
    }

    #[test]
    fn every_version_can_be_patched() {
        for version in FsVersion::ALL {
            let offsets = FsOffsets::new(version);
            let mut code = code(version);
            let plan = PatchPlan::new(&code, ADDRESS, version, &HOOKS).unwrap();
            for patch in plan.patches() {
                code[patch.offset as usize / 4] = patch.instruction;
            }

            let target =
                |offset: u32| branch_target(ADDRESS + u64::from(offset), code[offset as usize / 4]);
            assert_eq!(target(offsets.sdmmc_wrapper_read), HOOKS.read);
            assert_eq!(target(offsets.sdmmc_wrapper_write), HOOKS.write);
            assert_eq!(
                target(offsets.sdmmc_accessor_controller_close),
                HOOKS.controller_close
            );
            assert_eq!(
                target(offsets.rtld),
                (ADDRESS + u64::from(offsets.rtld))
                    .wrapping_add_signed(offsets.rtld_destination.into())
            );
            if let Some(offset) = offsets.sdmmc_accessor_controller_open {
                assert_eq!(target(offset.get()), HOOKS.controller_open);
            }
            if let Some(offset) = offsets.clkrst_set_min_v_clock_rate {
                assert_eq!(target(offset.get()), HOOKS.set_min_v_clock_rate);
            }
            if let Some(offset) = offsets.sd_das_init {
                assert_eq!(code[offset.get() as usize / 4], NOP);
            }
            for (i, path) in offsets.nintendo_paths.iter().enumerate() {
                let adrp = code[path.adrp_offset as usize / 4];
                let add = code[(path.adrp_offset + u32::from(path.add_rel_offset)) as usize / 4];
                assert_eq!(adrp & 0x1F, path.register.into());
                assert_eq!(add & 0x3FF, u32::from(path.register) * 0x21);
                let expected = match (version, i) {
                    (FsVersion::V1_0_0, 1) => HOOKS.contents_path,
                    _ => HOOKS.nintendo_path,
                };
                let address = ADDRESS + u64::from(path.adrp_offset);
                assert_eq!(loaded_address(address, adrp, add), expected);
            }
        }
    }

    #[test]
    fn instructions_match_an_assembler() {
        let code = [0x9000_0003, 0x9100_0063, NOP];
        let code = Code {
            code: &code,
            address: 0x1000,
        };
        let instruction = |target| code.branch(8, target).map(|patch| patch.instruction);
        assert_eq!(instruction(0x1000), Ok(0x17FF_FFFE));
        assert_eq!(instruction(0x100C), Ok(0x1400_0001));

        let reference = PathReference {
            register: 3,
            adrp_offset: 0,
            add_rel_offset: 4,
        };
        let patches = code.load_address(&reference, 0x5678).unwrap();
        // adrp x3, 0x5000 and add x3, x3, #0x678
        assert_eq!(
            patches.map(|patch| patch.instruction),
            [0x9000_0023, 0x9119_E063]
        );
    }

    #[test]
    fn wrong_code_is_refused() {
        let version = FsVersion::V19_0_0;
        let offsets = FsOffsets::new(version);
        let good = code(version);
        let plan = |code: &[u32]| PatchPlan::new(code, ADDRESS, version, &HOOKS).map(drop);

        let path = offsets.nintendo_paths[1];
        let add_offset = path.adrp_offset + u32::from(path.add_rel_offset);
        for (offset, instruction) in [
            (path.adrp_offset, 0x9000_001E),
            (path.adrp_offset, 0x1000_0000 | u32::from(path.register)),
            (path.adrp_offset, NOP),
            (add_offset, 0x9140_0000 | (u32::from(path.register) * 0x21)),
            (add_offset, 0x9100_0000 | 0x1F << 5),
            (add_offset, NOP),
            (offsets.sdmmc_wrapper_read, 0),
            (offsets.lock_mutex, 0),
        ] {
            let mut code = good.clone();
            code[offset as usize / 4] = instruction;
            assert_eq!(
                plan(&code),
                Err(PatchError::UnexpectedInstruction {
                    offset,
                    instruction
                })
            );
        }

        let short = &good[..offsets.sdmmc_wrapper_read as usize / 4];
        assert!(matches!(plan(short), Err(PatchError::OutsideOfCode { .. })));
        assert!(plan(&[]).is_err());
    }

    #[test]
    fn far_targets_are_refused() {
        let version = FsVersion::V5_0_0;
        let code = code(version);
        for hooks in [
            HookAddresses {
                read: ADDRESS + (1 << 30),
                ..HOOKS
            },
            HookAddresses {
                write: ADDRESS + 2,
                ..HOOKS
            },
            HookAddresses {
                nintendo_path: 0,
                ..HOOKS
            },
        ] {
            assert!(matches!(
                PatchPlan::new(&code, ADDRESS, version, &hooks),
                Err(PatchError::OutOfReach { .. })
            ));
        }
    }
}
