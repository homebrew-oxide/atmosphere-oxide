// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Mistakes in a description that end the program on the console, which does not say why. The
//! original tools pack such a program, and it can be right: some calls are never made.

use std::collections::BTreeSet;
use std::fmt::Write;

use ams_svc::SvcId;

use crate::descriptor::{array, bounded, field, flag, number, object, text};
use crate::elf::Elf;
use crate::{Descriptor, Error, Result};

/// `svc #0`. The number of the call is in bits 5 to 20.
const SVC: u32 = 0xD400_0001;
const NUMBER: u32 = 0x001F_FFE0;

/// The mistakes that every kind of program can have.
pub(crate) fn warnings(elf: &[u8], descriptor: &Descriptor) -> Result<Vec<String>> {
    let program = Elf::parse(elf)?.program()?;
    let missing = if flag(&descriptor.0, "is_64_bit", true)? {
        missing_calls(program.segments[0].1, descriptor)?
    } else {
        String::new()
    };
    let mut warnings = Vec::new();
    if !missing.is_empty() {
        warnings.push(format!(
            "the program contains system calls that the description does not allow, and the kernel \
             ends it at the first one. If it makes them, add them to `syscalls`:{missing}"
        ));
    }
    if stack_size(descriptor)? == 0 {
        warnings.push("the program has no stack, see `main_thread_stack_size`".to_owned());
    }
    Ok(warnings)
}

pub(crate) fn stack_size(descriptor: &Descriptor) -> Result<u64> {
    bounded(&descriptor.0, "main_thread_stack_size", u64::from(u32::MAX))
}

/// The lines for the description, each on a line of its own.
fn missing_calls(code: &[u8], descriptor: &Descriptor) -> Result<String> {
    let mut missing = String::new();
    for call in contained_calls(code).difference(&allowed_calls(descriptor)?) {
        let Some(name) = SvcId::from_raw(*call) else {
            continue;
        };
        let comma = if missing.is_empty() { "" } else { "," };
        write!(missing, "{comma}\n    \"svc{name:?}\": \"{call:#04x}\"").expect("it is a string");
    }
    Ok(missing)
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
