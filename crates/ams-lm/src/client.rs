// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sends the log of this program to the service `lm`.

use core::fmt::Write;

use ams_diag::{Record, print_record, process_name, replace_default_log_observer};
use ams_os::{Mutex, expect_success, system_tick, thread, tick_to_time_span};
use ams_results::{Result, svc};
use ams_sf::{SendProcessId, Session};
use ams_sm::ServiceManager;
use ams_util::BufferWriter;

use crate::{
    ChunkKey, LOG_GETTER_SERVICE_NAME, LOG_SERVICE_NAME, LogDestination, LogGetterClient,
    LogServiceClient, LoggerClient, PacketWriter,
};

const BUFFER_SIZE: usize = 0x400;

/// The longest text of a [`Record`], the end of the line and a zero.
const LINE_SIZE: usize = 0x101;

struct Log {
    logger: LoggerClient<Session>,
    buffer: [u8; BUFFER_SIZE],
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

/// Sends the log of this program to the service `lm` from now on.
///
/// The program ends if the service does not take a line later.
///
/// # Panics
///
/// Panics if the program does this already.
#[doc(alias = "Initialize")]
pub fn initialize(services: &ServiceManager) -> Result {
    initialize_with_session(Session::new(services.get_service(LOG_SERVICE_NAME)?)?)
}

/// Uses a session of `lm` that is already open.
///
/// # Panics
///
/// See [`initialize`].
pub fn initialize_with_session(session: Session) -> Result {
    let logger = LogServiceClient::from(session).open_logger(SendProcessId)?;
    let logger = logger.ok_or(svc::INVALID_HANDLE)?;
    let previous = LOG.lock().replace(Log {
        logger,
        buffer: [0; BUFFER_SIZE],
    });
    assert!(previous.is_none(), "the log already goes to the service");
    replace_default_log_observer(send_record);
    Ok(())
}

/// Prints the log of this program to the debug output of the kernel again.
#[doc(alias = "Finalize")]
pub fn finalize() {
    replace_default_log_observer(print_record);
    *LOG.lock() = None;
}

/// Sets the destination for the logs of all programs.
///
/// Does nothing before [`initialize`].
pub fn set_destination(destination: LogDestination) {
    if let Some(log) = &*LOG.lock() {
        // The logs go on to the old destination after an error.
        let _ = log.logger.set_destination(destination);
    }
}

/// Opens the service with the text of all logs. Only one program can have it.
pub fn open_log_getter(services: &ServiceManager) -> Result<LogGetterClient<Session>> {
    Ok(Session::new(services.get_service(LOG_GETTER_SERVICE_NAME)?)?.into())
}

#[doc(alias = "LogManagerLogObserver")]
fn send_record(record: &Record<'_>) {
    let mut log = LOG.lock();
    let Some(Log { logger, buffer }) = &mut *log else {
        // Another thread ended this just now.
        return;
    };
    let mut packet = PacketWriter::new(buffer, record.severity, record.verbosity, |packet| {
        expect_success(logger.log(packet));
        true
    });

    let uptime = tick_to_time_span(system_tick()).as_secs();
    packet.push(ChunkKey::USER_SYSTEM_CLOCK, &uptime.to_le_bytes());
    packet.push(ChunkKey::LINE_NUMBER, &record.line.to_le_bytes());
    packet.push_text(ChunkKey::FILE_NAME, record.file);
    packet.push_text(ChunkKey::FUNCTION_NAME, record.path);
    packet.push_text(ChunkKey::MODULE_NAME, record.module);
    packet.push_text(ChunkKey::THREAD_NAME, &thread::current().name());
    packet.push_text(ChunkKey::PROCESS_NAME, process_name());

    let mut line = [0; LINE_SIZE];
    let mut writer = BufferWriter::new(&mut line);
    // The writer does not fail.
    let _ = writeln!(writer, "{}", record.message);
    let line = str::from_utf8(writer.as_bytes()).unwrap_or(record.message);
    packet.push_text(ChunkKey::TEXT_LOG, line);
}
