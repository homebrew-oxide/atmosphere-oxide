// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Restarts the console, with a program from the SD card if there is one.
//!
//! The functions take the console as an argument, because the handler for crashes must not depend
//! on a lock.

use alloc::vec;
use core::sync::atomic::Ordering::Relaxed;
use core::sync::atomic::{AtomicU8, AtomicU64};

use ams_common::FatalErrorContext;
use ams_fs::{FileSystem, OpenMode, ReadOption};
use ams_results::Result;
use bytemuck::Zeroable;

use crate::{Console, RebootTarget, sd_card, settings};

const IRAM_BASE: u64 = 0x4000_0000;
const IRAM_SIZE: u64 = 0x4_0000;
const IRAM_PAYLOAD_BASE: u64 = 0x4001_0000;
const IRAM_FATAL_ERROR_CONTEXT: u64 = IRAM_PAYLOAD_BASE + 0x2_E000;

/// The largest program that the console can start instead of the system.
#[doc(alias = "IramPayloadMaxSize")]
pub const PAYLOAD_MAX_SIZE: usize = 0x2_4000;

const PAGE_SIZE: usize = 0x1000;

/// Unused memory has this value everywhere.
const FILL: u8 = 0xCC;

#[repr(align(0x1000))]
struct Page([u8; PAGE_SIZE]);

/// A part of a page that fits on the stack of the handler for crashes.
#[derive(Clone, Copy, Zeroable)]
#[repr(C, align(0x100))]
struct Chunk([u64; 0x20]);

/// The kernel and the secure monitor read this memory while the program can change it.
#[repr(align(0x1000))]
struct Payload([AtomicU64; PAYLOAD_MAX_SIZE / 8]);

static PAYLOAD: Payload = Payload([const { AtomicU64::new(0) }; PAYLOAD_MAX_SIZE / 8]);

/// What a normal restart of the system becomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum RebootType {
    Standard,
    ToRcm,
    ToPayload,
    ByPmic,
}

static REBOOT_TYPE: AtomicU8 = AtomicU8::new(RebootType::ToRcm as u8);

fn set_reboot_type(reboot_type: RebootType) {
    REBOOT_TYPE.store(reboot_type as u8, Relaxed);
}

fn is_reboot_type(reboot_type: RebootType) -> bool {
    REBOOT_TYPE.load(Relaxed) == reboot_type as u8
}

fn copy_chunks(console: &dyn Console, address: u64, chunks: impl Iterator<Item = Chunk>) {
    let addresses = (address..).step_by(size_of::<Chunk>());
    for (address, chunk) in addresses.zip(chunks) {
        // Nothing can be done about an error, and the console restarts anyway.
        let _ = console.copy_to_iram(address, bytemuck::cast_slice(&chunk.0));
    }
}

fn copy_payload_to_iram(console: &dyn Console) {
    static CLEAR: Page = Page([FILL; PAGE_SIZE]);
    for address in (IRAM_BASE..IRAM_BASE + IRAM_SIZE).step_by(PAGE_SIZE) {
        let _ = console.copy_to_iram(address, &CLEAR.0);
    }
    let (chunks, _) = PAYLOAD.0.as_chunks::<0x20>();
    let chunks = chunks
        .iter()
        .map(|words| Chunk(words.each_ref().map(|word| word.load(Relaxed))));
    copy_chunks(console, IRAM_PAYLOAD_BASE, chunks);
}

/// Returns whether [`reboot_system`] replaces the restart of the system.
#[doc(alias = "IsRebootManaged")]
pub fn is_reboot_managed() -> bool {
    !is_reboot_type(RebootType::Standard)
}

/// Restarts the console in the way that the user prefers.
#[doc(alias = "RebootSystem")]
pub fn reboot_system(console: &dyn Console) {
    if is_reboot_type(RebootType::ByPmic) {
        console.force_reboot(RebootTarget::Pmic);
    } else if is_reboot_type(RebootType::ToRcm) {
        console.force_reboot(RebootTarget::Rcm);
    } else {
        copy_payload_to_iram(console);
        console.force_reboot(RebootTarget::IramPayload);
    }
}

#[doc(alias = "ShutdownSystem")]
pub fn shutdown_system(console: &dyn Console) {
    console.force_shutdown();
}

/// Restarts the console and shows a report about a crash.
#[doc(alias = "RebootForFatalError")]
pub fn reboot_to_fatal_error(console: &dyn Console, context: &FatalErrorContext) {
    copy_payload_to_iram(console);
    let chunks = bytemuck::bytes_of(context).chunks(size_of::<Chunk>());
    let chunks = chunks.map(|bytes| {
        let mut chunk = Chunk([u64::from_ne_bytes([FILL; 8]); 0x20]);
        bytemuck::cast_slice_mut(&mut chunk.0)[..bytes.len()].copy_from_slice(bytes);
        chunk
    });
    copy_chunks(console, IRAM_FATAL_ERROR_CONTEXT, chunks);
    console.force_reboot(RebootTarget::FatalError);
}

fn store_payload(payload: &[u8]) {
    let mut chunks = payload.chunks(8);
    for word in &PAYLOAD.0 {
        let mut bytes = [FILL; 8];
        if let Some(chunk) = chunks.next() {
            bytes[..chunk.len()].copy_from_slice(chunk);
        }
        word.store(u64::from_ne_bytes(bytes), Relaxed);
    }
}

/// Sets the program that starts with the next restart. Newer consoles cannot do that.
///
/// # Panics
///
/// Panics if the program is larger than [`PAYLOAD_MAX_SIZE`].
#[doc(alias = "SetRebootPayload")]
pub fn set_reboot_payload(console: &dyn Console, payload: &[u8]) {
    if console.is_mariko() {
        return;
    }
    assert!(
        payload.len() <= PAYLOAD_MAX_SIZE,
        "the payload is too large"
    );
    store_payload(payload);
    console.register_reboot_payload(&PAYLOAD.0);
    set_reboot_type(RebootType::ToPayload);
}

/// Loads the program from the SD card. If that does not work, the one from the start of the console
/// stays.
#[doc(alias = "LoadRebootPayload")]
pub(crate) fn load_reboot_payload(console: &dyn Console, file_system: &dyn FileSystem) -> Result {
    if console.is_mariko() {
        return Ok(());
    }
    let path = sd_card::atmosphere_path("reboot_payload.bin")?;
    let file = file_system.open_file(path.as_path(), OpenMode::READ)?;
    let mut payload = vec![0; PAYLOAD_MAX_SIZE];
    let size = file.read(0, &mut payload, ReadOption::empty())?;
    store_payload(&payload[..size]);
    set_reboot_type(RebootType::ToPayload);
    Ok(())
}

/// Uses the way to restart that is in the settings.
#[doc(alias = "DetectPreferredRebootFunctionality")]
pub(crate) fn detect_preferred_reboot_type(console: &dyn Console) {
    let mut value = [0; 0x3F];
    let size = settings::read_item(b"atmosphere", b"power_menu_reboot_function", &mut value);
    let value = &value[..size.unwrap_or(0)];
    let value = value.split(|&byte| byte == 0).next().unwrap_or_default();
    let is = |name: &str| value.eq_ignore_ascii_case(name.as_bytes());
    if console.is_mariko() {
        set_reboot_type(RebootType::ByPmic);
    } else if is("stock") || is("normal") || is("standard") {
        set_reboot_type(RebootType::Standard);
    } else if is("rcm") {
        set_reboot_type(RebootType::ToRcm);
    } else if is("payload") {
        set_reboot_type(RebootType::ToPayload);
    }
}
