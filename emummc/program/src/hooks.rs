// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

//! The functions that replace those of the file system process.

use core::ffi::c_void;
use core::slice;
use core::sync::atomic::{AtomicBool, Ordering};

use ams_emummc::{
    Config, ConfigPaths, FatalReason, FsVersion, HookAddresses, MAX_EXTENTS, NintendoPaths, Storage,
};
use ams_fat::Extent;
use ams_sdmmc::{Buffer, SD_CARD_WORK_BUFFER_SIZE, SECTOR_SIZE};

use crate::card::{Card, CardMemory, TRANSFER_ERROR};
use crate::cell::{Exclusive, StartupCell};
use crate::code::ProcessCode;
use crate::console::Console;
use crate::fatal::fatal;
use crate::file_system::{Accessor, FileSystem, Slot};
use crate::monitor;

/// Everything that the hooks need.
struct Program {
    file_system: FileSystem,
    storage: Storage,
    card: Exclusive<Card>,
    /// Whether this program is the only user of the SD card and so has to take
    /// the mutex for it.
    has_sd_card: AtomicBool,
    /// Whether any request read from the SD card itself.
    was_read: AtomicBool,
    /// Set when the process closes the eMMC.
    is_closed: AtomicBool,
}

static PROGRAM: StartupCell<Program> = StartupCell::new();
static PATHS: StartupCell<NintendoPaths> = StartupCell::new();

/// Does not share cache lines with anything else.
#[repr(align(64))]
struct WorkBuffer([u8; SD_CARD_WORK_BUFFER_SIZE.next_multiple_of(64)]);

static WORK_BUFFER: Exclusive<WorkBuffer> = Exclusive::new(WorkBuffer([0; _]));
static EXTENTS: Exclusive<[Extent; MAX_EXTENTS]> = Exclusive::new(
    [Extent {
        start: 0,
        sector: 0,
    }; MAX_EXTENTS],
);

/// Prepares everything and changes the code of the process at `address`.
///
/// # Safety
///
/// The file system process must be there, not running yet, with this program as
/// its only thread.
#[doc(alias = "__init")]
pub unsafe fn install(address: usize) {
    let mut paths = ConfigPaths::new();
    let config = monitor::emummc_config(&mut paths)
        .map_err(|_| FatalReason::GetConfig)
        .and_then(|registers| Config::new(registers, &paths))
        .unwrap_or_else(|reason| fatal(reason));

    // SAFETY: There are no other threads.
    let paths = unsafe { PATHS.set(NintendoPaths::new(&config)) };
    let is_first = config.version == FsVersion::V1_0_0;
    let nintendo_path = if is_first {
        paths.album.as_ptr()
    } else {
        paths.path.as_ptr()
    };
    let hooks = HookAddresses {
        read: read as *const () as u64,
        write: write as *const () as u64,
        controller_open: controller_open as *const () as u64,
        controller_close: controller_close as *const () as u64,
        set_min_v_clock_rate: set_min_v_clock_rate as *const () as u64,
        nintendo_path: nintendo_path as u64,
        contents_path: paths.contents.as_ptr() as u64,
    };
    // SAFETY: The caller promises that the code of the process is there.
    let code =
        unsafe { ProcessCode::new(address) }.unwrap_or_else(|_| fatal(FatalReason::BadResult));
    // SAFETY: The process does not run yet, and the hooks are made for it.
    unsafe { code.patch(config.version, &hooks) };

    let console = Console::new(config.version.firmware());
    console.enable_regulator_bus();
    let (Some(work_buffer), Some(extents)) = (WORK_BUFFER.take(), EXTENTS.take()) else {
        fatal(FatalReason::BadResult);
    };
    let memory = CardMemory {
        work_buffer: &mut work_buffer.0,
        extents,
    };
    let program = Program {
        // SAFETY: The offsets were just used to check and change the code.
        file_system: unsafe { FileSystem::new(code.address(), config.version) },
        storage: config.storage,
        card: Exclusive::new(Card::new(console, memory)),
        has_sd_card: AtomicBool::new(true),
        was_read: AtomicBool::new(false),
        is_closed: AtomicBool::new(false),
    };
    // SAFETY: There are no other threads.
    unsafe { PROGRAM.set(program) };
}

impl Program {
    /// Answers a request for the eMMC or the SD card.
    fn transfer(&self, slot: Slot, accessor: Accessor, sector: u32, buffer: Buffer<'_>) -> u64 {
        let range = buffer.as_slice().as_ptr_range();
        let range = range.start.addr()..range.end.addr();
        let file_system = &self.file_system;
        let mut lock = file_system.lock(self.has_sd_card.load(Ordering::Relaxed));
        let is_done = self.card.with(|card| {
            card.prepare(file_system, &self.storage, accessor, range);
            if slot == Slot::Mmc {
                let partition = file_system
                    .active_partition()
                    .unwrap_or_else(|| fatal(FatalReason::InvalidAccessor));
                return !self.is_closed.load(Ordering::Relaxed)
                    && card
                        .transfer_image(file_system, partition, sector, buffer)
                        .is_ok();
            }

            let is_first_read = buffer.is_read() && !self.was_read.swap(true, Ordering::Relaxed);
            if is_first_read && card.leave_to_file_system() {
                self.has_sd_card.store(false, Ordering::Relaxed);
                lock.release_sd_card();
            }
            card.transfer(file_system, sector, buffer).is_ok()
        });
        if is_done { 0 } else { TRANSFER_ERROR }
    }

    /// Returns the driver of the process for a slot.
    fn accessor(&self, slot: i32, reason: FatalReason) -> (Slot, Accessor) {
        let slot = Slot::from_raw(slot).unwrap_or_else(|| fatal(FatalReason::InvalidAccessor));
        let accessor = self
            .file_system
            .accessor(slot)
            .unwrap_or_else(|| fatal(reason));
        (slot, accessor)
    }
}

/// Returns the size of a transfer, or `None` if the buffer cannot hold it.
fn transfer_size(buffer: *const u8, buffer_size: u64, count: u32) -> Option<usize> {
    let size = count as usize * SECTOR_SIZE;
    (!buffer.is_null() && size as u64 <= buffer_size).then_some(size)
}

/// # Safety
///
/// `buffer` must be valid for writes of `buffer_size` bytes.
#[doc(alias = "sdmmc_wrapper_read")]
pub unsafe extern "C" fn read(
    buffer: *mut u8,
    buffer_size: u64,
    slot: i32,
    sector: u32,
    count: u32,
) -> u64 {
    let program = PROGRAM.get();
    let (slot, accessor) = program.accessor(slot, FatalReason::ReadNoAccessor);
    if slot == Slot::GameCard {
        // SAFETY: The caller promises that the buffer is valid.
        return unsafe { accessor.read_write(sector, count, buffer, buffer_size, true) };
    }
    let Some(size) = transfer_size(buffer, buffer_size, count) else {
        return TRANSFER_ERROR;
    };
    // SAFETY: The caller promises that the buffer is valid, and nobody else
    // uses it before the function returns.
    let buffer = unsafe { slice::from_raw_parts_mut(buffer, size) };
    program.transfer(slot, accessor, sector, Buffer::FromDevice(buffer))
}

/// # Safety
///
/// `buffer` must be valid for reads of `buffer_size` bytes.
#[doc(alias = "sdmmc_wrapper_write")]
pub unsafe extern "C" fn write(
    slot: i32,
    sector: u32,
    count: u32,
    buffer: *const u8,
    buffer_size: u64,
) -> u64 {
    let program = PROGRAM.get();
    let (slot, accessor) = program.accessor(slot, FatalReason::WriteNoAccessor);
    if slot == Slot::GameCard {
        // SAFETY: The caller promises that the buffer is valid, and a write to
        // the device does not change it.
        return unsafe {
            accessor.read_write(sector, count, buffer.cast_mut(), buffer_size, false)
        };
    }
    let Some(size) = transfer_size(buffer, buffer_size, count) else {
        return TRANSFER_ERROR;
    };
    // SAFETY: As for `read`.
    let data = unsafe { slice::from_raw_parts(buffer, size) };
    program.transfer(slot, accessor, sector, Buffer::ToDevice(data))
}

#[doc(alias = "sdmmc_wrapper_controller_open")]
extern "C" fn controller_open(slot: i32) -> u64 {
    let program = PROGRAM.get();
    let (slot, accessor) = program.accessor(slot, FatalReason::OpenAccessor);
    // Nobody may use the SD card while the process starts it.
    let _lock = (slot == Slot::SdCard).then(|| {
        program
            .file_system
            .lock(program.has_sd_card.load(Ordering::Relaxed))
    });
    accessor.open()
}

#[doc(alias = "sdmmc_wrapper_controller_close")]
extern "C" fn controller_close(slot: i32) -> u64 {
    let program = PROGRAM.get();
    let (slot, accessor) = program.accessor(slot, FatalReason::CloseAccessor);
    match slot {
        // The image still needs the SD card.
        Slot::SdCard => 0,
        Slot::Mmc => {
            if matches!(program.storage, Storage::Files { .. }) {
                program.is_closed.store(true, Ordering::Relaxed);
            }
            let (_, sd_card) = program.accessor(1, FatalReason::CloseAccessor);
            sd_card.close();
            accessor.close()
        }
        Slot::GameCard => accessor.close(),
    }
}

/// A session with the clock service.
#[repr(C)]
struct ClockSession {
    vtable: *const ClockSessionVtable,
}

#[repr(C)]
struct ClockSessionVtable {
    others: [*const c_void; 9],
    set_min_v_clock_rate: unsafe extern "C" fn(*mut ClockSession, u32, u32) -> u32,
}

/// Accepts that the regulator of the SD card is already on.
///
/// # Safety
///
/// `session` must point to a pointer to a valid session.
#[doc(alias = "clkrst_set_min_v_clock_rate")]
unsafe extern "C" fn set_min_v_clock_rate(session: *mut *mut ClockSession, rate: u32) -> u32 {
    const ALREADY_ON: u32 = 0x6C0;
    const ALLOWED_ERROR: u32 = 0xAC0;

    // SAFETY: The caller promises that the pointer is valid.
    let session = unsafe { *session };
    // SAFETY: As above.
    let vtable = unsafe { (*session).vtable };
    // SAFETY: Every session has a table with this function.
    let set = unsafe { (*vtable).set_min_v_clock_rate };
    // SAFETY: This is the call that the hooked function makes.
    match unsafe { set(session, rate, rate) } {
        0 | ALREADY_ON => 0,
        ALLOWED_ERROR => ALLOWED_ERROR,
        _ => fatal(FatalReason::BadResult),
    }
}
