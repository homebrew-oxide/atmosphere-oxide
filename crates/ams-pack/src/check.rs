// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Mistakes in a description that end the program on the console, which does not say why.

use std::collections::BTreeSet;
use std::fmt::Write;

use ams_svc::SvcId;

use crate::descriptor::{array, bounded, field, flag, number, object, text};
use crate::elf::Program;
use crate::{Descriptor, Error, Result};

/// `svc #0`. The number of the call is in bits 5 to 20.
const SVC: u32 = 0xD400_0001;
const NUMBER: u32 = 0x001F_FFE0;

const PAGE: u64 = 0x1000;

/// Checks that the program may do what it does.
pub(crate) fn program(program: &Program<'_>, descriptor: &Descriptor) -> Result<()> {
    let json = &descriptor.0;
    let stack_size = bounded(json, "main_thread_stack_size", u64::from(u32::MAX))?;
    if stack_size == 0 || !stack_size.is_multiple_of(PAGE) {
        return Err(Error::new(
            "`main_thread_stack_size` must be a multiple of 0x1000, or the program does not start",
        ));
    }
    if !flag(json, "is_64_bit", true)? {
        return Ok(());
    }
    let allowed = allowed_calls(descriptor)?;
    let mut missing = String::new();
    for call in contained_calls(program.segments[0].1).difference(&allowed) {
        let Some(name) = SvcId::from_raw(*call) else {
            continue;
        };
        let comma = if missing.is_empty() { "" } else { "," };
        write!(missing, "{comma}\n    \"svc{name:?}\": \"{call:#04x}\"").expect("it is a string");
    }
    if missing.is_empty() {
        return Ok(());
    }
    Err(Error::new(format!(
        "the kernel ends the program at a system call that the description does not allow. The \
         program contains these, so add them to `syscalls`:{missing}"
    )))
}

/// Checks that the service manager accepts a program that is not an initial process.
pub(crate) fn services(descriptor: &Descriptor) -> Result<()> {
    for key in ["service_access", "service_host"] {
        if let Some(list) = descriptor.0.get(key)
            && !array(list)?.is_empty()
        {
            return Ok(());
        }
    }
    Err(Error::new(
        "the console does not start a program without services. Name one in `service_access`, for \
         example \"fatal:u\"",
    ))
}

fn contained_calls(code: &[u8]) -> BTreeSet<u32> {
    let (words, _) = code.as_chunks();
    words
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .filter(|word| word & !NUMBER == SVC)
        .map(|word| (word & NUMBER) >> 5)
        .collect()
}

fn allowed_calls(descriptor: &Descriptor) -> Result<BTreeSet<u32>> {
    let mut calls = BTreeSet::new();
    for capability in array(field(&descriptor.0, "kernel_capabilities")?)? {
        let capability = object(capability)?;
        if text(capability, "type")? == "syscalls" {
            for id in object(field(capability, "value")?)?.values() {
                calls.insert(number(id)? as u32);
            }
        }
    }
    Ok(calls)
}
