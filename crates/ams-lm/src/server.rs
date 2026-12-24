// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Takes the logs of all programs, and sends them to their destinations.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use ams_diag::{Record, Severity, print_record};
use ams_host_socket::{HostConnection, HostListener, HostSockets};
use ams_os::multi_wait::wait_any;
use ams_os::{ClearMode, Event, Mutex, system_tick, thread, tick_to_time_span};
use ams_psc::{PmModule, PmModuleId, PmState};
use ams_results::{Result, sf};
use ams_sf::{AutoSelect, ClientProcessId, InBuffer, Object, ObjectPool, OutBuffer, ServerManager};
use ams_sm::{ServiceManager, ServiceName};
use ams_util::{KIB, TimeSpan};

use crate::buffer::{LogBuffer, TextBuffer};
use crate::packet::add_to_clocks;
use crate::sd_card::{Detection, SdCardLogger, UserTime};
use crate::{
    ChunkKey, Config, ILogGetter, ILogService, ILogger, LogDestination, Packet, PacketHeader,
    PacketWriter, Platform, TextParser,
};

pub const LOG_SERVICE_NAME: ServiceName = ServiceName::new("lm");
pub const LOG_GETTER_SERVICE_NAME: ServiceName = ServiceName::new("lm:get");

/// The port for programs on a computer.
const HOST_PORT_NAME: &str = "iywys@$LogManager";

/// The largest amount of logs that wait for their destinations.
const BUFFER_SIZE: usize = 128 * KIB;

const LOG_SESSIONS: usize = 42;
const LOG_GETTER_SESSIONS: usize = 1;
const MAX_DOMAIN_OBJECTS: usize = 61;

/// Serves the two services of [`LogManager`].
pub type Server =
    ServerManager<2, { LOG_SESSIONS + LOG_GETTER_SESSIONS }, 0x400, 31, MAX_DOMAIN_OBJECTS>;

/// The server for logs, which has to be a `static`.
///
/// ```no_run
/// use ams_lm::{Config, LogManager, Platform, Server};
/// use ams_sm::ServiceManager;
///
/// static LOGS: LogManager = LogManager::new();
/// static SERVER: Server = Server::new();
///
/// fn serve(services: &ServiceManager) -> ams_results::Result {
///     LOGS.register(&SERVER, services)?;
///     // Other threads have to call `LOGS.flush_logs(..)`, `LOGS.follow_power_state(services)` and,
///     // for programs on a computer, `LOGS.serve_host(..)`.
///     SERVER.run();
///     Ok(())
/// }
/// ```
pub struct LogManager {
    buffer: LogBuffer<BUFFER_SIZE>,
    /// How many packets were lost since the last packet that tells about it.
    dropped_packets: Mutex<u64>,
    destination: AtomicU32,
    /// Finds the text for the debug output.
    uart: Mutex<TextParser>,
    /// The text for the client of `lm:get`.
    #[doc(alias = "g_is_logging_to_custom_sink")]
    is_getter_enabled: AtomicBool,
    getter: Mutex<(TextParser, TextBuffer<{ 32 * KIB }>)>,
    is_sleeping: AtomicBool,
    stop: Event,
    /// Whether there is a connection to a computer.
    host_connected: Event,
    /// Whether the last logs are on the SD card.
    sd_card_logging: Event,
    listener: Mutex<Option<Arc<dyn HostListener>>>,
    host: Mutex<Option<Arc<dyn HostConnection>>>,
    /// The `static` that this is, for the loggers.
    owner: Mutex<Option<&'static Self>>,
    loggers: ObjectPool<Logger, MAX_DOMAIN_OBJECTS>,
}

impl LogManager {
    #[expect(clippy::large_unopt_stack_frames, clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            buffer: LogBuffer::new(),
            dropped_packets: Mutex::new(0),
            destination: AtomicU32::new(LogDestination::TARGET_MANAGER.bits()),
            uart: Mutex::new(TextParser::new()),
            is_getter_enabled: AtomicBool::new(false),
            getter: Mutex::new((TextParser::new(), TextBuffer::new())),
            is_sleeping: AtomicBool::new(false),
            stop: Event::new(false, ClearMode::Manual),
            host_connected: Event::new(false, ClearMode::Manual),
            sd_card_logging: Event::new(false, ClearMode::Manual),
            listener: Mutex::new(None),
            host: Mutex::new(None),
            owner: Mutex::new(None),
            loggers: ObjectPool::new(),
        }
    }

    /// Registers `lm` and `lm:get`.
    #[doc(alias = "InitializeIpcServer")]
    pub fn register(&'static self, server: &Server, services: &ServiceManager) -> Result {
        let port = services.register_service(LOG_SERVICE_NAME, LOG_SESSIONS as u32, false)?;
        server.register_object(port, self.log_service());
        let port = services.register_service(
            LOG_GETTER_SERVICE_NAME,
            LOG_GETTER_SESSIONS as u32,
            false,
        )?;
        server.register_object(port, self.log_getter());
        Ok(())
    }

    /// Returns the object for `lm`.
    pub fn log_service(&'static self) -> Object<dyn ILogService> {
        *self.owner.lock() = Some(self);
        Object::from_static(self)
    }

    /// Returns the object for `lm:get`.
    pub fn log_getter(&'static self) -> Object<dyn ILogGetter> {
        Object::from_static(self)
    }

    fn destination(&self) -> LogDestination {
        LogDestination::from_bits_retain(self.destination.load(Ordering::Relaxed))
    }

    /// Returns whether a thread sends logs now, so that there will be room in the buffer.
    fn is_flush_available(&self) -> bool {
        !self.is_sleeping.load(Ordering::Relaxed)
            && !self.stop.try_wait()
            && (self.host_connected.try_wait() || self.sd_card_logging.try_wait())
    }

    fn drop_packet(&self) {
        *self.dropped_packets.lock() += 1;
    }

    /// Adds a packet of the server itself to the log.
    fn push_event(&self, process_id: u64, key: ChunkKey, data: &[u8]) -> bool {
        const MAX_DATA_SIZE: usize = 10;
        let mut buffer = [0; PacketHeader::SIZE + MAX_DATA_SIZE];
        let mut is_pushed = false;
        let mut packet = PacketWriter::new(&mut buffer, Severity::Info, 0, |packet| {
            let mut write = |target: &mut [u8]| target.copy_from_slice(packet);
            is_pushed = self.buffer.try_push(packet.len(), &mut write);
            is_pushed
        })
        .with_process_id(process_id);
        packet.push(key, data);
        drop(packet);
        is_pushed
    }

    /// Adds a packet about the start or the end of the log of a program.
    #[doc(alias("PushLogSessionBegin", "PushLogSessionEnd"))]
    fn push_session_event(&self, process_id: u64, key: ChunkKey) {
        if !self.push_event(process_id, key, &[1]) {
            self.drop_packet();
        }
    }

    /// Adds a packet with the number of lost packets, if there are any.
    #[doc(alias = "PushLogPacketDropCountIfExists")]
    fn push_drop_count(&self) {
        let mut count = self.dropped_packets.lock();
        if *count == 0 {
            return;
        }
        // There is an own key for it, but logs have the number under this one.
        let key = ChunkKey::LINE_NUMBER;
        *count = match self.push_event(0, key, &count.to_le_bytes()) {
            true => 0,
            false => *count + 1,
        };
    }

    #[doc(alias = "PutLogToTargetManager")]
    fn put_to_buffer(&self, header: &PacketHeader, payload: InBuffer<'_, AutoSelect>) {
        let size = PacketHeader::SIZE + payload.len();
        let mut write = |target: &mut [u8]| {
            let (first, second) = target.split_at_mut(PacketHeader::SIZE);
            first.copy_from_slice(bytemuck::bytes_of(header));
            payload.copy_to(second);
        };
        let is_pushed = if self.is_flush_available() {
            self.buffer.push(size, &mut write)
        } else {
            self.buffer.try_push(size, &mut write)
        };
        if !is_pushed {
            self.drop_packet();
        }
    }

    /// Prints the text to the debug output of the kernel. Only builds with logs do this, and only if
    /// there is enough memory for a copy of the packet.
    fn put_to_uart(&self, header: PacketHeader, payload: InBuffer<'_, AutoSelect>) {
        let mut copy = Vec::new();
        if !ams_diag::ENABLED || copy.try_reserve_exact(payload.len()).is_err() {
            return;
        }
        copy.resize(payload.len(), 0);
        payload.copy_to(&mut copy);
        let packet = Packet {
            header,
            payload: &copy,
        };
        let severity = match packet.header.severity {
            0 => Severity::Trace,
            1 => Severity::Info,
            2 => Severity::Warn,
            3 => Severity::Error,
            _ => Severity::Fatal,
        };
        let module = packet.module_name().unwrap_or_default();
        self.uart.lock().parse(&packet, |text| {
            for chunk in text.utf8_chunks() {
                for message in chunk.valid().lines() {
                    print_record(&Record {
                        severity,
                        verbosity: packet.header.verbosity,
                        module: str::from_utf8(module).unwrap_or_default(),
                        file: "",
                        line: 0,
                        path: "",
                        message,
                    });
                }
            }
        });
    }

    /// Adds the text to the buffer for `lm:get`.
    #[doc(alias = "PutLogToCustomSink")]
    fn put_to_getter(&self, header: &PacketHeader, payload: InBuffer<'_, AutoSelect>) {
        let (parser, buffer) = &mut *self.getter.lock();
        let read = |offset, target: &mut [u8]| payload.skip(offset).copy_to(target);
        parser.find_text(header, payload.len(), read, |text| {
            buffer.push(text.len(), |target| {
                payload.skip(text.start).copy_to(target);
            });
        });
    }

    /// Sends logs to the SD card and to a computer until [`Self::stop`].
    ///
    /// Without this, the oldest logs stay in the buffer and new ones are lost when it is full.
    #[doc(alias = "FlushThreadFunction")]
    pub fn flush_logs(&self, config: &Config, platform: &dyn Platform) {
        let mut detection = Detection::new(platform);
        let mut sd_card = SdCardLogger::default();
        let mut time = UserTime::default();
        let mut is_clock_updated = false;
        loop {
            let is_flushed = self.buffer.flush(|data| {
                // The buffer comes back if nobody took it.
                if !is_clock_updated {
                    let now = time.get(platform);
                    let uptime = tick_to_time_span(system_tick()).as_secs();
                    add_to_clocks(data, now.0 - uptime);
                }
                let is_sent = self.send_to_host(data);
                let is_written = config.is_sd_card_enabled && {
                    let is_written = sd_card.write(data, config, platform, &mut time);
                    self.set_sd_card_logging(is_written);
                    is_written
                };
                is_clock_updated = !is_sent && !is_written;
                !is_clock_updated
            });
            if is_flushed {
                self.push_drop_count();
            }
            if !self.wait_for_flush(&mut detection, platform) {
                break;
            }
        }
        self.set_sd_card_logging(false);
    }

    /// Waits until there is a destination, and returns `false` at the end of the server.
    fn wait_for_flush(&self, detection: &mut Detection, platform: &dyn Platform) -> bool {
        loop {
            wait_any(&mut [
                (&self.stop).into(),
                (&self.host_connected).into(),
                (&self.sd_card_logging).into(),
                (&detection.event).into(),
            ]);
            if self.stop.try_wait() {
                return false;
            }
            if self.host_connected.try_wait() || self.sd_card_logging.try_wait() {
                return true;
            }
            if detection.update(platform) && detection.is_inserted {
                return true;
            }
        }
    }

    #[doc(alias = "SdLoggingObserver")]
    fn set_sd_card_logging(&self, is_available: bool) {
        self.set_destination_available(&self.sd_card_logging, &self.host_connected, is_available);
    }

    #[doc(alias = "HostConnectionObserver")]
    fn set_host_connected(&self, is_available: bool) {
        self.set_destination_available(&self.host_connected, &self.sd_card_logging, is_available);
    }

    fn set_destination_available(&self, event: &Event, other: &Event, is_available: bool) {
        if is_available {
            event.signal();
        } else if event.try_wait() {
            event.clear();
            if !other.try_wait() {
                self.buffer.cancel_pushes();
            }
        }
    }

    /// Sends data to the computer, and returns whether it got all of it.
    #[doc(alias("LogServerProxy", "Send"))]
    fn send_to_host(&self, mut data: &[u8]) -> bool {
        while !data.is_empty() {
            let Some(host) = self.host.lock().clone() else {
                return false;
            };
            match host.send(data) {
                Some(size) => data = &data[size.min(data.len())..],
                None => {
                    host.shut_down();
                    thread::sleep(TimeSpan::from_secs(1));
                    return false;
                }
            }
        }
        true
    }

    /// Takes connections from a computer, one after the other, until [`Self::stop`].
    #[doc(alias("StartLogServerProxy", "LoopAuto"))]
    pub fn serve_host(&self, sockets: &dyn HostSockets) {
        loop {
            if let Some(listener) = sockets.bind(HOST_PORT_NAME)
                && listener.listen()
            {
                *self.listener.lock() = Some(listener.clone());
                self.accept_hosts(&*listener);
                *self.listener.lock() = None;
            }
            if self.stop.wait_timeout(TimeSpan::from_secs(1)) {
                return;
            }
        }
    }

    fn accept_hosts(&self, listener: &dyn HostListener) {
        while !self.stop.try_wait() {
            let Some(connection) = listener.accept() else {
                return;
            };
            *self.host.lock() = Some(connection.clone());
            self.set_host_connected(true);
            // What the computer sends means nothing, but this ends with the connection.
            while connection.receive(&mut [0]) == Some(1) {}
            *self.host.lock() = None;
            self.set_host_connected(false);
        }
    }

    /// Follows the power state of the console. A thread has to do this while the server runs.
    ///
    /// Only returns if the service for power states fails.
    #[doc(alias = "LoopIpcServer")]
    pub fn follow_power_state(&self, services: &ServiceManager) -> Result {
        let dependencies = [PmModuleId::TMA_HOST_IO, PmModuleId::FS];
        let module = PmModule::open(services, PmModuleId::LM, &dependencies, ClearMode::Manual)?;
        let mut previous = PmState::UNKNOWN;
        loop {
            module.event().wait();
            module.event().clear();
            let (state, _) = module.request()?;
            self.change_power_state(previous, state);
            previous = state;
            module.acknowledge(state)?;
        }
    }

    /// Programs do not wait for room in the buffer while the console sleeps.
    pub fn change_power_state(&self, previous: PmState, state: PmState) {
        match (previous, state) {
            (PmState::ESSENTIAL_SERVICES_AWAKE, PmState::MINIMUM_AWAKE) => {
                self.is_sleeping.store(false, Ordering::Relaxed);
            }
            (PmState::MINIMUM_AWAKE, PmState::SLEEP_READY) | (_, PmState::SHUTDOWN_READY) => {
                self.is_sleeping.store(true, Ordering::Relaxed);
            }
            _ => {}
        }
    }

    /// Lets [`Self::flush_logs`] and [`Self::serve_host`] return. They cannot start again.
    #[doc(alias("FinalizeFlushThread", "StopLogServerProxy"))]
    pub fn stop(&self) {
        self.stop.signal();
        self.buffer.close();
        self.buffer.cancel_pushes();
        if let Some(host) = &*self.host.lock() {
            host.shut_down();
        }
        if let Some(listener) = &*self.listener.lock() {
            listener.close();
        }
    }
}

impl fmt::Debug for LogManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogManager").finish_non_exhaustive()
    }
}

impl ILogService for LogManager {
    fn open_logger(&self, client: ClientProcessId) -> Result<Object<dyn ILogger>> {
        let logs = self.owner.lock().ok_or(sf::PRECONDITION_VIOLATION)?;
        let logger = logs.loggers.insert(Logger::new(logs, client.0));
        Ok(logger.ok_or(sf::hipc::OUT_OF_SESSIONS)?)
    }
}

impl ILogGetter for LogManager {
    fn start_logging(&self) -> Result {
        self.is_getter_enabled.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn stop_logging(&self) -> Result {
        self.is_getter_enabled.store(false, Ordering::Relaxed);
        Ok(())
    }

    fn log(&self, mut message: OutBuffer<'_, AutoSelect>) -> Result<(i64, u32)> {
        let (_, buffer) = &mut *self.getter.lock();
        let (text, dropped) = buffer.take(message.len());
        Ok((message.copy_from(text) as i64, dropped))
    }
}

/// Takes the logs of one program.
#[doc(alias = "LoggerImpl")]
struct Logger {
    logs: &'static LogManager,
    process_id: u64,
}

impl Logger {
    fn new(logs: &'static LogManager, process_id: u64) -> Self {
        logs.push_session_event(process_id, ChunkKey::LOG_SESSION_BEGIN);
        Self { logs, process_id }
    }
}

impl Drop for Logger {
    fn drop(&mut self) {
        self.logs
            .push_session_event(self.process_id, ChunkKey::LOG_SESSION_END);
    }
}

impl ILogger for Logger {
    fn log(&self, message: InBuffer<'_, AutoSelect>) -> Result {
        let logs = self.logs;
        let payload = message.skip(PacketHeader::SIZE);
        // Nintendo's server also ignores packets with a wrong size.
        let header = message.read::<PacketHeader>(0);
        let Some(mut header) = header.filter(|it| it.payload_size as usize == payload.len()) else {
            return Ok(());
        };
        header.process_id = self.process_id;

        let destination = logs.destination();
        if destination.contains(LogDestination::TARGET_MANAGER) {
            logs.put_to_buffer(&header, payload);
        }
        if destination.contains(LogDestination::UART)
            || (destination.contains(LogDestination::UART_IF_SLEEP) && logs.is_flush_available())
        {
            logs.put_to_uart(header, payload);
        }
        if logs.is_getter_enabled.load(Ordering::Relaxed) {
            logs.put_to_getter(&header, payload);
        }
        Ok(())
    }

    fn set_destination(&self, destination: LogDestination) -> Result {
        self.logs
            .destination
            .store(destination.bits(), Ordering::Relaxed);
        Ok(())
    }
}
