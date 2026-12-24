// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A log of all requests on the SD card, for people who write hosts files.

use alloc::boxed::Box;
use alloc::string::String;
use core::fmt::{self, Write};

use ams_diag::log;
use ams_fs::{CreateOption, File, OpenMode, Path, WriteOption};
use ams_mitm_core::sd_card;
use ams_os::Mutex;
use ams_results::Result;

pub(crate) const FOLDER: Path<'static> = Path::from_static("/atmosphere/logs");
const PATH: Path<'static> = Path::from_static("/atmosphere/logs/dns_mitm_debug.log");

struct DebugLog {
    file: Box<dyn File>,
    end: i64,
}

static LOG: Mutex<Option<DebugLog>> = Mutex::new(None);

fn open() -> Result<DebugLog> {
    let file_system = sd_card::file_system()?;
    // An error that matters comes back when the file is opened.
    let _ = file_system.create_directory(FOLDER);
    let _ = file_system.create_file(PATH, 0, CreateOption::empty());
    let file = file_system.open_file(PATH, OpenMode::READ_WRITE | OpenMode::ALLOW_APPEND)?;
    let end = file.size()?;
    Ok(DebugLog { file, end })
}

#[doc(alias = "InitializeDebug")]
pub(crate) fn start_log() {
    match open() {
        Ok(file) => *LOG.lock() = Some(file),
        Err(error) => log!("cannot open dns_mitm_debug.log: {error}"),
    }
    write_log(format_args!("\n---\n"));
}

/// Adds text to the log if the user switched it on. After an error there is no log any more.
#[doc(alias = "LogDebug")]
pub(crate) fn write_log(text: fmt::Arguments<'_>) {
    let mut log = LOG.lock();
    let Some(file) = &mut *log else {
        return;
    };
    let mut line = String::new();
    let _ = line.write_fmt(text);
    match file
        .file
        .write(file.end, line.as_bytes(), WriteOption::FLUSH)
    {
        Ok(()) => file.end += line.len() as i64,
        Err(error) => {
            log!("cannot write to dns_mitm_debug.log: {error}");
            *log = None;
        }
    }
}
