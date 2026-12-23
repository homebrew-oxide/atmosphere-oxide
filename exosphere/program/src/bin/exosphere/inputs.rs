// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the build gets from outside of this program: other programs as raw
//! binaries, which are empty if they are missing, and keys.

use core::mem::MaybeUninit;

use ams_exo_boot::VolatileKeys;
use bytemuck::{Pod, Zeroable};
use exosphere_program::BootProcessorPrograms;
use exosphere_program::smc::CallKeys;

macro_rules! input {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/", $name))
    };
}

/// The first code of the monitor, for the start of the image.
#[used]
#[unsafe(link_section = ".start")]
static START: [u8; input!("start.bin").len()] = *input!("start.bin");

/// The first code of a core that wakes.
#[used]
#[unsafe(link_section = ".warm_start")]
static WARM_START: [u8; input!("warm_start.bin").len()] = *input!("warm_start.bin");

mod keys {
    include!(concat!(env!("OUT_DIR"), "/keys.rs"));
}

macro_rules! join_keys {
    ($($name:ident)*) => {
        join(&[$(match &keys::$name {
            Some(key) => Some(key),
            None => None,
        }),*])
    };
}

// In the order of the fields.
const BOOT_KEYS: Option<VolatileKeys> = join_keys! {
    EXOSPHERE_BOOT_CONFIG_MODULUS
    EXOSPHERE_PACKAGE2_MODULUS_DEV
    EXOSPHERE_PACKAGE2_MODULUS_PROD
    EXOSPHERE_PACKAGE2_KEY_SOURCE
    EXOSPHERE_MASTER_KEY_SOURCE
    EXOSPHERE_DEVICE_MASTER_KEY_SOURCE_KEK_SOURCE
    EXOSPHERE_MARIKO_MASTER_KEK_SOURCE_DEV
    EXOSPHERE_MARIKO_MASTER_KEK_SOURCE_PROD
    EXOSPHERE_MASTER_KEY_VECTORS_DEV
    EXOSPHERE_MASTER_KEY_VECTORS_PROD
    EXOSPHERE_DEVICE_MASTER_KEY_SOURCE_SOURCES
    EXOSPHERE_DEVICE_MASTER_KEK_SOURCES_DEV
    EXOSPHERE_DEVICE_MASTER_KEK_SOURCES_PROD
};
const CALL_KEYS: Option<CallKeys> = join_keys! {
    EXOSPHERE_SEAL_KEY_SOURCES
    EXOSPHERE_KEY_TYPE_SOURCES
    EXOSPHERE_SEAL_KEY_MASKS
    EXOSPHERE_CALIBRATION_KEY_SOURCE
    EXOSPHERE_ES_COMMON_KEY_SOURCES
    EXOSPHERE_ES_SEAL_KEY_SOURCE
    EXOSPHERE_SECURE_DATA_SOURCE
    EXOSPHERE_SECURE_DATA_COUNTERS
    EXOSPHERE_SECURE_DATA_TWEAKS
};
pub const HAS_KEYS: bool = BOOT_KEYS.is_some() && CALL_KEYS.is_some();

#[used]
#[unsafe(link_section = ".boot_keys")]
static BOOT_KEYS_OR_ZEROS: VolatileKeys = or_zeros(BOOT_KEYS);
pub static CALL_KEYS_OR_ZEROS: CallKeys = or_zeros(CALL_KEYS);

pub const PROGRAMS: BootProcessorPrograms = BootProcessorPrograms {
    sleep: input!("sc7fw.bin"),
    reboot: input!("rebootstub.bin"),
};

pub const fn zeroed<T: Zeroable>() -> T {
    // SAFETY: The type allows this.
    unsafe { MaybeUninit::zeroed().assume_init() }
}

const fn or_zeros<T: Pod>(value: Option<T>) -> T {
    match value {
        Some(value) => value,
        None => zeroed(),
    }
}

/// Puts the parts of a structure together, if all of them are there.
const fn join<T: Pod>(parts: &[Option<&[u8]>]) -> Option<T> {
    let mut result = MaybeUninit::<T>::uninit();
    let mut size = 0;
    let mut index = 0;
    while index < parts.len() {
        let Some(part) = parts[index] else {
            return None;
        };
        assert!(part.len() <= size_of::<T>() - size, "too many keys");
        let target = result.as_mut_ptr().cast::<u8>().wrapping_add(size);
        // SAFETY: The assertion makes sure that there is room for the part.
        unsafe { target.copy_from_nonoverlapping(part.as_ptr(), part.len()) };
        size += part.len();
        index += 1;
    }
    assert!(size == size_of::<T>(), "too few keys");
    // SAFETY: The parts have filled all of it, and the type allows all values.
    Some(unsafe { result.assume_init() })
}
