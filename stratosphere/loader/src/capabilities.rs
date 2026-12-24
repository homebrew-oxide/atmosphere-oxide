// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The kernel capabilities that a program asks for, and those that its owner may give it.

use ams_ldr::ProgramInfoFlags;
use ams_results::{Error, Result, ldr};

/// One descriptor. The number of ones at its end is its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Capability(u32);

/// The kinds of descriptors.
#[doc(alias = "CapabilityId")]
mod kind {
    pub const KERNEL_FLAGS: u32 = 3;
    pub const SYSCALL_MASK: u32 = 4;
    pub const MAP_RANGE: u32 = 6;
    pub const MAP_PAGE: u32 = 7;
    pub const MAP_REGION: u32 = 10;
    pub const INTERRUPT_PAIR: u32 = 11;
    pub const APPLICATION_TYPE: u32 = 13;
    pub const KERNEL_VERSION: u32 = 14;
    pub const HANDLE_TABLE: u32 = 15;
    pub const DEBUG_FLAGS: u32 = 16;
    pub const EMPTY: u32 = 32;
}

#[doc(alias = "SizeMax")]
const MAP_RANGE_PAGES_END: u32 = 0x10_0000;

#[doc(alias = "NoMapping")]
const NO_REGION: u32 = 0;

#[doc(alias = "EmptyInterruptId")]
const NO_INTERRUPT: u32 = 0x3FF;

const ALLOW_DEBUG: u32 = 1 << 0;
const FORCE_DEBUG: u32 = 1 << 2;

impl Capability {
    /// Creates a descriptor whose only field is `value`.
    #[doc(alias = "Encode")]
    const fn new(kind: u32, value: u32) -> Self {
        Self(((1 << kind) - 1) | (value << (kind + 1)))
    }

    #[doc(alias = "GetCapabilityId")]
    const fn kind(self) -> u32 {
        self.0.trailing_ones()
    }

    /// Returns the bits after the kind.
    const fn value(self) -> u32 {
        self.0 >> (self.kind() + 1)
    }

    /// Returns some of the bits after the kind.
    const fn field(self, start: u32, count: u32) -> u32 {
        (self.value() >> start) & ((1 << count) - 1)
    }

    /// Returns the error if a program does not get the descriptor.
    const fn error(self) -> Error {
        match self.kind() {
            kind::KERNEL_FLAGS => ldr::INVALID_CAPABILITY_KERNEL_FLAGS,
            kind::SYSCALL_MASK => ldr::INVALID_CAPABILITY_SYSCALL_MASK,
            kind::MAP_RANGE => ldr::INVALID_CAPABILITY_MAP_RANGE,
            kind::MAP_PAGE => ldr::INVALID_CAPABILITY_MAP_PAGE,
            kind::MAP_REGION => ldr::INVALID_CAPABILITY_MAP_REGION,
            kind::INTERRUPT_PAIR => ldr::INVALID_CAPABILITY_INTERRUPT_PAIR,
            kind::APPLICATION_TYPE => ldr::INVALID_CAPABILITY_APPLICATION_TYPE,
            kind::KERNEL_VERSION => ldr::INVALID_CAPABILITY_KERNEL_VERSION,
            kind::HANDLE_TABLE => ldr::INVALID_CAPABILITY_HANDLE_TABLE,
            kind::DEBUG_FLAGS => ldr::INVALID_CAPABILITY_DEBUG_FLAGS,
            _ => ldr::UNKNOWN_CAPABILITY,
        }
    }
}

/// Descriptors in a file. They do not have to be aligned there, and bytes that are too few for one
/// more descriptor do not count.
fn descriptors(data: &[u8]) -> impl Iterator<Item = Capability> + Clone {
    let descriptors = data.as_chunks().0.iter();
    descriptors.map(|&bytes| Capability(u32::from_le_bytes(bytes)))
}

/// Changes descriptors in a file.
fn update(data: &mut [u8], change: impl Fn(Capability) -> Option<Capability>) {
    for bytes in data.as_chunks_mut().0 {
        if let Some(Capability(changed)) = change(Capability(u32::from_le_bytes(*bytes))) {
            *bytes = changed.to_le_bytes();
        }
    }
}

/// Checks that a program only asks for what it may get.
///
/// This does not find everything that the kernel refuses. A program can also have fewer descriptors
/// than it needs to start.
#[doc(alias = "TestCapability")]
pub fn check(allowed: &[u8], requested: &[u8]) -> Result {
    let allowed = descriptors(allowed);
    let mut requested = descriptors(requested);
    while let Some(capability) = requested.next() {
        let is_allowed = match capability.kind() {
            kind::EMPTY => true,
            kind::MAP_RANGE => requested
                .next()
                .is_some_and(|size| is_range_allowed(allowed.clone(), capability, size)),
            _ => is_allowed(allowed.clone(), capability),
        };
        if !is_allowed {
            return Err(capability.error());
        }
    }
    Ok(())
}

fn is_allowed(allowed: impl Iterator<Item = Capability> + Clone, capability: Capability) -> bool {
    let mut limits = allowed.filter(|limit| limit.kind() == capability.kind());
    match capability.kind() {
        kind::KERNEL_FLAGS => limits.next().is_some_and(|limit| {
            // Where the lowest and the highest priority are, and the lowest and the highest core.
            [[(6, 6), (0, 6)], [(12, 8), (20, 8)]]
                .into_iter()
                .all(|fields| {
                    let range = |capability: Capability| {
                        fields.map(|(start, count)| capability.field(start, count))
                    };
                    let ([first, last], [limit_first, limit_last]) =
                        (range(capability), range(limit));
                    limit_first <= first && first <= last && last <= limit_last
                })
        }),
        kind::SYSCALL_MASK | kind::MAP_PAGE => limits.any(|limit| limit == capability),
        kind::APPLICATION_TYPE | kind::KERNEL_VERSION => limits.next() == Some(capability),
        kind::MAP_REGION => [0, 7, 14].into_iter().all(|start| {
            let region = |capability: Capability, start| {
                let is_read_only = capability.field(start + 6, 1) != 0;
                (capability.field(start, 6), is_read_only)
            };
            let (requested, is_read_only) = region(capability, start);
            requested == NO_REGION
                || limits.clone().any(|limit| {
                    let allowed = [0, 7, 14].map(|start| region(limit, start));
                    allowed.contains(&(requested, false))
                        || is_read_only && allowed.contains(&(requested, true))
                })
        }),
        kind::INTERRUPT_PAIR => {
            let ids = |capability: Capability| [0, 10].map(|start| capability.field(start, 10));
            ids(capability).into_iter().all(|id| {
                limits.clone().any(|limit| {
                    let allowed = ids(limit);
                    allowed == [NO_INTERRUPT; 2] || allowed.contains(&id)
                })
            })
        }
        kind::HANDLE_TABLE => limits
            .next()
            .is_some_and(|limit| capability.field(0, 10) <= limit.field(0, 10)),
        kind::DEBUG_FLAGS => {
            capability.field(0, 3).count_ones() <= 1
                && limits
                    .next()
                    .is_some_and(|limit| limit.0 & capability.0 == capability.0)
        }
        _ => false,
    }
}

/// Returns whether a program gets a range of physical memory, which has two descriptors.
fn is_range_allowed(
    mut allowed: impl Iterator<Item = Capability>,
    start: Capability,
    size: Capability,
) -> bool {
    let range = |start: Capability, size: Capability| {
        let first = start.field(0, 24);
        (first..=first + size.field(0, 24), size.field(0, 24))
    };
    let flags = |start: Capability, size: Capability| [start, size].map(|part| part.field(24, 1));

    if size.kind() != kind::MAP_RANGE {
        return false;
    }
    let (pages, count) = range(start, size);
    if count >= MAP_RANGE_PAGES_END {
        return false;
    }
    while let Some(limit) = allowed.next() {
        if limit.kind() != kind::MAP_RANGE {
            continue;
        }
        let limit_size = allowed.next().filter(|size| size.kind() == kind::MAP_RANGE);
        let Some(limit_size) = limit_size else {
            return false;
        };
        let (limit_pages, limit_count) = range(limit, limit_size);
        if limit_count < MAP_RANGE_PAGES_END
            && flags(start, size) == flags(limit, limit_size)
            && limit_pages.contains(pages.start())
            && pages.end() <= limit_pages.end()
        {
            return true;
        }
    }
    false
}

/// Returns what the process manager has to know about the capabilities of a program.
#[doc(alias = "MakeProgramInfoFlag")]
pub fn program_info_flags(data: &[u8]) -> ProgramInfoFlags {
    let flags = descriptors(data).map(|capability| match capability.kind() {
        kind::APPLICATION_TYPE => {
            let bits = ProgramInfoFlags::from_bits_retain(capability.field(0, 3) as u16);
            let application_type = bits.application_type();
            match application_type {
                ProgramInfoFlags::INVALID_TYPE => ProgramInfoFlags::empty(),
                _ => application_type,
            }
        }
        kind::DEBUG_FLAGS if capability.value() & ALLOW_DEBUG != 0 => ProgramInfoFlags::ALLOW_DEBUG,
        _ => ProgramInfoFlags::empty(),
    });
    flags.collect()
}

/// Gives capabilities the type and the permission for debuggers in `flags`.
#[doc(alias = "UpdateProgramInfoFlag")]
pub fn set_program_info_flags(data: &mut [u8], flags: ProgramInfoFlags) {
    let application_type = u32::from(flags.application_type().bits());
    let allow_debug = u32::from(flags.contains(ProgramInfoFlags::ALLOW_DEBUG));
    update(data, |capability| match capability.kind() {
        kind::APPLICATION_TYPE => Some(Capability::new(kind::APPLICATION_TYPE, application_type)),
        kind::DEBUG_FLAGS => {
            let others = capability.field(0, 3) & !ALLOW_DEBUG;
            Some(Capability::new(kind::DEBUG_FLAGS, others | allow_debug))
        }
        _ => None,
    });
}

/// Lets the homebrew loader debug all programs.
///
/// Since 19.0.0 only one of the flags can be set. This is the one that allows the most.
#[doc(alias = "FixDebugCapabilityForHbl")]
pub fn force_debug(data: &mut [u8]) {
    update(data, |capability| {
        (capability.kind() == kind::DEBUG_FLAGS)
            .then_some(Capability::new(kind::DEBUG_FLAGS, FORCE_DEBUG))
    });
}
