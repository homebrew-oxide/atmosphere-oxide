// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the build gets from outside of this program: the training programs as raw
//! binaries, and keys.

use core::ptr;

use ams_fusee_core::keys::KeySources;
use ams_fusee_program::Error;
use ams_fusee_program::horizon::PROGRAM_AREA_SIZE;

const TRAINING: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/training.bin"));

/// The training programs behind this one, for the tool that builds `package3`.
#[used]
#[unsafe(link_section = ".overlays")]
static OVERLAYS: [u8; 3 * PROGRAM_AREA_SIZE] = match TRAINING.first_chunk() {
    Some(programs) => *programs,
    None => [0; _],
};

/// The hashes of the training programs for Erista and Mariko.
#[used]
#[unsafe(link_section = ".hashes")]
static HASHES: [u32; 2] = [0; 2];

/// Returns nothing if the build did not get the training programs.
pub fn training_hashes() -> Result<[u32; 2], Error> {
    if TRAINING.is_empty() {
        return Err(Error::MissingTraining);
    }
    // SAFETY: This reads a variable. The compiler must not use the value that it
    // knows, because `ams-pack` changes it.
    Ok(unsafe { ptr::read_volatile(&raw const HASHES) })
}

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
static KEY_SOURCES: Option<[u8; size_of::<KeySources>()]> = join_keys! {
    FUSEE_MARIKO_MASTER_KEK
    FUSEE_MARIKO_DEV_MASTER_KEK
    FUSEE_ERISTA_MASTER_KEK
    FUSEE_KEYBLOB_KEY
    FUSEE_MASTER_KEY
    FUSEE_DEVICE_KEY
    FUSEE_DEVICE_MASTER_KEY_SOURCE_KEK
    FUSEE_DEVICE_MASTER_KEY_SOURCES
    FUSEE_DEVICE_MASTER_KEKS
    FUSEE_DEV_DEVICE_MASTER_KEKS
    FUSEE_MASTER_KEYS
    FUSEE_DEV_MASTER_KEYS
    FUSEE_PERSONALIZED_KEK_KEK
    FUSEE_PERSONALIZED_KEY_KEK
    FUSEE_STORAGE_KEK
    FUSEE_SYSTEM_PARTITION_KEYS
    FUSEE_PACKAGE2_KEY
    FUSEE_WARMBOOT_MODULUS
    FUSEE_DEV_WARMBOOT_MODULUS
};

pub fn key_sources() -> Result<&'static KeySources, Error> {
    let sources = KEY_SOURCES.as_ref().ok_or(Error::MissingKeys)?;
    Ok(bytemuck::from_bytes(sources))
}

/// Puts the parts of a structure together, if all of them are there.
const fn join<const SIZE: usize>(parts: &[Option<&[u8]>]) -> Option<[u8; SIZE]> {
    let mut result = [0; SIZE];
    let mut rest: &mut [u8] = &mut result;
    let mut index = 0;
    while index < parts.len() {
        let Some(part) = parts[index] else {
            return None;
        };
        let (output, others) = rest.split_at_mut(part.len());
        output.copy_from_slice(part);
        rest = others;
        index += 1;
    }
    assert!(rest.is_empty(), "too few keys");
    Some(result)
}
