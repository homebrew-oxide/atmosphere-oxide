// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use ams_ncm_types::ProgramId;
use ams_os::sync::WaitStatus;
use ams_os::thread::{HIGHEST_PRIORITY, ThreadOptions, ThreadStorage, sleep};
use ams_os::{ConditionVariable, KernelEvent, Mutex, MutexGuard, expect_success};
use ams_pm::DebugMonitor;
use ams_results::{Result, svc};
use ams_svc_user::{debug_active_process, wait_synchronization_single};
use ams_util::TimeSpan;

use crate::annex::{Annex, Contents};
use crate::commands::{Commands, Failed, MEMORY_BUFFER_SIZE};
use crate::debug_registers::DebugRegisters;
use crate::events::EventHandler;
use crate::monitor::Command;
use crate::packet::{Frame, MAX_PACKET_SIZE, PacketMode, Received};
use crate::process::DebugProcess;
use crate::text::{Text, decode_hex, leading_number, until_zero};
use crate::transport::{Listener, Session, Stream, Transport};

/// How long to wait for the program before looking for other things to do.
const POLL_INTERVAL: TimeSpan = TimeSpan::from_millis(20);

/// How long the debugger waits until the server has attached to a program.
const ATTACH_TIMEOUT: TimeSpan = TimeSpan::from_secs(2);

/// The most output of a `monitor` command. The reply has two characters for each byte.
const MAX_OUTPUT_SIZE: usize = MAX_PACKET_SIZE / 2;

/// The wish to debug a process.
#[derive(Debug)]
struct Attach {
    /// The ID of the process, until the thread for events takes it.
    process_id: Option<u64>,
    is_done: bool,
}

struct Buffers {
    packet: [u8; MAX_PACKET_SIZE],
    reply: Frame,
    memory: [u8; MEMORY_BUFFER_SIZE],
    annex: Annex,
}

/// Lets one debugger at a time debug one program at a time.
///
/// It is large, so it has to be a static variable.
#[doc(alias = "GdbServerImpl")]
pub struct GdbServer<S> {
    session: Session<S>,
    mode: Mutex<PacketMode>,
    process: Mutex<DebugProcess>,
    attach: Mutex<Attach>,
    attach_requested: ConditionVariable,
    attach_done: ConditionVariable,
    /// The process that a `monitor wait` found. It does not run yet.
    waiting_process_id: Mutex<Option<u64>>,
    /// The thread for events has to end.
    is_killed: AtomicBool,
    buffers: Mutex<Buffers>,
    event_packet: Mutex<Frame>,
    events_thread: ThreadStorage<0x5000>,
}

impl<S> fmt::Debug for GdbServer<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GdbServer")
            .field("session", &self.session)
            .field("is_killed", &self.is_killed)
            .finish_non_exhaustive()
    }
}

impl<S: Stream> GdbServer<S> {
    #[allow(clippy::large_unopt_stack_frames, reason = "it runs at compile time")]
    pub const fn new(registers: &'static DebugRegisters) -> Self {
        Self {
            session: Session::new(),
            mode: Mutex::new(PacketMode { no_ack: false }),
            process: Mutex::new(DebugProcess::new(registers)),
            attach: Mutex::new(Attach {
                process_id: None,
                is_done: false,
            }),
            attach_requested: ConditionVariable::new(),
            attach_done: ConditionVariable::new(),
            waiting_process_id: Mutex::new(None),
            is_killed: AtomicBool::new(false),
            buffers: Mutex::new(Buffers {
                packet: [0; MAX_PACKET_SIZE],
                reply: Frame::new(),
                memory: [0; MEMORY_BUFFER_SIZE],
                annex: Annex::new(),
            }),
            event_packet: Mutex::new(Frame::new()),
            events_thread: ThreadStorage::new(),
        }
    }

    /// Serves one debugger after the other.
    #[doc(alias = "GdbServerThreadFunction")]
    pub fn run(
        &'static self,
        transport: &impl Transport<Stream = S>,
        monitor: &'static DebugMonitor,
    ) -> ! {
        loop {
            if let Ok(listener) = transport.bind() {
                while listener.listen().is_ok() {
                    while let Ok(stream) = listener.accept() {
                        self.serve(stream, monitor);
                    }
                }
            }
            sleep(TimeSpan::from_secs(1));
        }
    }

    /// Serves a debugger until it disconnects.
    #[doc(alias = "LoopProcess")]
    pub fn serve(&'static self, stream: S, monitor: &'static DebugMonitor) {
        self.is_killed.store(false, Relaxed);
        self.mode.lock().no_ack = false;
        *self.waiting_process_id.lock() = None;
        self.attach.lock().process_id = None;

        let receive_thread = self.session.open(stream);
        let options = ThreadOptions::new("dmnt.Events", HIGHEST_PRIORITY - 1);
        let events_thread = self
            .events_thread
            .spawn(&options, || self.watch_processes(monitor));
        let events_thread = expect_success(events_thread);

        self.answer_packets(monitor);

        self.session.close(receive_thread);
        {
            let _attach = self.attach.lock();
            self.is_killed.store(true, Relaxed);
            self.attach_requested.notify_all();
        }
        events_thread.join();
        self.process.lock().detach();
    }

    fn answer_packets(&self, monitor: &DebugMonitor) {
        let Buffers {
            packet,
            reply: frame,
            memory,
            annex,
        } = &mut *self.buffers.lock();
        while self.session.is_valid() && self.session.wait_for_input() {
            // The thread for events can send as long as there is no packet.
            let received = self.mode.lock().receive(&self.session, packet);

            let mut reply = frame.content();
            let mut process = None;
            let result = match received {
                Received::Nothing => continue,
                Received::Break => {
                    self.interrupt();
                    continue;
                }
                Received::TooLarge => Err(Failed),
                Received::Packet(size) => {
                    let packet = until_zero(&packet[..size]);
                    if let Some(command) = packet.strip_prefix(b"qRcmd,") {
                        self.run_console_command(command, memory, annex, monitor, &mut reply)
                    } else {
                        let result = self.attach_if_asked(packet);
                        let process = process.insert(self.process.lock());
                        self.run_command(packet, result, process, memory, annex, &mut reply)
                    }
                }
            };
            if result.is_err() {
                reply.push(b"E01");
            }

            // The next event of the program must not overtake the reply, so the process stays
            // locked.
            let size = reply.len();
            let is_break = self.mode.lock().send(&self.session, frame, size);
            drop(process);
            if is_break {
                self.interrupt();
            }
        }
    }

    fn interrupt(&self) {
        // The kernel refuses it if the program has just ended.
        let _ = self.process.lock().interrupt();
    }

    fn run_command(
        &self,
        packet: &[u8],
        attached: Option<Result<(), Failed>>,
        process: &mut MutexGuard<'_, DebugProcess>,
        memory: &mut [u8; MEMORY_BUFFER_SIZE],
        annex: &mut Annex,
        reply: &mut Text<'_>,
    ) -> Result<(), Failed> {
        let mut no_ack = false;
        let mut is_killed = false;
        let mut commands = Commands {
            process,
            reply,
            memory,
            annex,
            no_ack: &mut no_ack,
            is_killed: &mut is_killed,
        };
        let result = match attached {
            Some(Ok(())) if commands.process.is_attached() => {
                commands.stop_reply();
                Ok(())
            }
            Some(_) => Err(Failed),
            None => commands.run(packet),
        };
        if no_ack {
            self.mode.lock().no_ack = true;
        }
        if is_killed {
            self.is_killed.store(true, Relaxed);
        }
        result
    }

    /// Lets the thread for events attach to a process if a packet asks for it.
    #[doc(alias = "vAttach")]
    fn attach_if_asked(&self, packet: &[u8]) -> Option<Result<(), Failed>> {
        let process_id = leading_number(packet.strip_prefix(b"vAttach;")?);
        if process_id == 0 || self.process.lock().is_attached() {
            return Some(Err(Failed));
        }
        let mut attach = self.attach.lock();
        *attach = Attach {
            process_id: Some(process_id),
            is_done: false,
        };
        self.attach_requested.notify_all();
        while !attach.is_done {
            let status = self.attach_done.wait_timeout(&mut attach, ATTACH_TIMEOUT);
            if status == WaitStatus::TimedOut {
                attach.process_id = None;
                break;
            }
        }
        Some(Ok(()))
    }

    #[doc(alias = "qRcmd")]
    fn run_console_command(
        &self,
        command: &[u8],
        memory: &mut [u8; MEMORY_BUFFER_SIZE],
        annex: &mut Annex,
        monitor: &DebugMonitor,
        reply: &mut Text<'_>,
    ) -> Result<(), Failed> {
        let text = &mut memory[..command.len() / 2];
        if !decode_hex(command, text) {
            return Err(Failed);
        }
        let command = Command::parse(until_zero(text));
        let found = match command {
            Command::WaitForApplication => {
                let event = monitor.hook_to_create_application_process()?;
                self.wait_for_process(&event)?;
                Some(monitor.application_process_id()?)
            }
            Command::WaitForProgram(program_id) => {
                let program_id = ProgramId(program_id);
                let event = monitor.hook_to_create_process(program_id)?;
                self.wait_for_process(&event)?;
                Some(monitor.process_id(program_id)?)
            }
            _ => None,
        };
        annex.write(Contents::Console, MAX_OUTPUT_SIZE, |output| match found {
            Some(process_id) => {
                *self.waiting_process_id.lock() = Some(process_id);
                output.print(format_args!("Send `attach {process_id:#x}` to attach.\n"));
            }
            None => command.run(&self.process.lock(), output),
        });
        reply.push_hex(annex.text());
        Ok(())
    }

    /// Waits until the process manager has created a process, or until the debugger is gone.
    fn wait_for_process(&self, event: &KernelEvent) -> Result<(), Failed> {
        while !event.wait_timeout(POLL_INTERVAL) {
            if !self.session.is_valid() {
                return Err(Failed);
            }
        }
        Ok(())
    }

    /// Attaches to processes and handles their events.
    #[doc(alias = "DebugEventsThread")]
    fn watch_processes(&self, monitor: &DebugMonitor) {
        while let Some(process_id) = self.next_process() {
            let result = self.attach_to(process_id, monitor);
            self.attach.lock().is_done = true;
            self.attach_done.notify_all();
            if result.is_ok() {
                self.handle_events();
            }
            self.process.lock().detach();
        }
    }

    /// Waits until the debugger wants to attach to a process.
    fn next_process(&self) -> Option<u64> {
        let mut attach = self.attach.lock();
        self.attach_requested.wait_while(&mut attach, |attach| {
            !self.is_killed.load(Relaxed) && attach.process_id.is_none()
        });
        match self.is_killed.load(Relaxed) {
            true => None,
            false => attach.process_id.take(),
        }
    }

    fn attach_to(&self, process_id: u64, monitor: &DebugMonitor) -> Result {
        self.process
            .lock()
            .begin_attach(debug_active_process(process_id)?);
        let is_waiting = |waiting: &mut u64| *waiting == process_id;
        if self.waiting_process_id.lock().take_if(is_waiting).is_some() {
            monitor.start_process(process_id)?;
        }

        let mut is_started = false;
        loop {
            self.wait_for_event()?;
            let mut process = self.process.lock();
            if process.take_initial_event(&mut is_started)? {
                return process.complete_attach(monitor);
            }
        }
    }

    /// Waits for the next event of the process. Returns an error if there is no process any more.
    fn wait_for_event(&self) -> Result {
        loop {
            // Others can use the process in the meantime.
            let debug = self.process.lock().debug()?;
            let result = wait_synchronization_single(debug, POLL_INTERVAL.as_nanos());
            if self.is_killed.load(Relaxed) {
                return Err(svc::CANCELLED);
            }
            if result != Err(svc::TIMED_OUT) {
                return result;
            }
        }
    }

    #[doc(alias = "ProcessDebugEvents")]
    fn handle_events(&self) {
        let mut handler = EventHandler::default();
        let mut frame = self.event_packet.lock();
        while self.wait_for_event().is_ok() {
            let mut packet = frame.content();
            {
                let mut process = self.process.lock();
                let Ok(event) = process.next_event() else {
                    continue;
                };
                if handler.handle(&mut process, &event, &mut packet) {
                    self.is_killed.store(true, Relaxed);
                }
            }
            let size = packet.len();
            if size != 0 && self.mode.lock().send(&self.session, &mut frame, size) {
                self.interrupt();
            }
        }
    }
}
