// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! NSP, a program with its permissions as the loader takes it from the SD card.

use crate::elf::Elf;
use crate::{Descriptor, Result, check, npdm, nso, pfs0};

/// Packs a program for `atmosphere/contents/<program ID>/exefs.nsp`.
///
/// Fails for mistakes in the description that would end the program on the console without a reason,
/// such as a system call that is not allowed.
pub fn from_elf(elf: &[u8], descriptor: &Descriptor) -> Result<Vec<u8>> {
    check::program(&Elf::parse(elf)?.program()?, descriptor)?;
    check::services(descriptor)?;
    let main = nso::from_elf(elf, None)?;
    let meta = npdm::from_descriptor(descriptor)?;
    pfs0::build(&[("main", &main), ("main.npdm", &meta)])
}
