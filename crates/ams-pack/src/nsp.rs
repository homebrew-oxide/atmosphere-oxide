// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! NSP, a program with its permissions as the loader takes it from the SD card.

use crate::{Descriptor, Result, check, npdm, nso, pfs0};

/// What is likely to end the program on the console, such as a system call that the description does
/// not allow.
pub fn warnings(elf: &[u8], descriptor: &Descriptor) -> Result<Vec<String>> {
    check::warnings(elf, descriptor)
}

/// Packs a program for `atmosphere/contents/<program ID>/exefs.nsp`.
///
/// Fails if the description has no services, because the console does not start such a program.
pub fn from_elf(elf: &[u8], descriptor: &Descriptor) -> Result<Vec<u8>> {
    check::services(descriptor)?;
    let main = nso::from_elf(elf, None)?;
    let meta = npdm::from_descriptor(descriptor)?;
    pfs0::build(&[("main", &main), ("main.npdm", &meta)])
}
