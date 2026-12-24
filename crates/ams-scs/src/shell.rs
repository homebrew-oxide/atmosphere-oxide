// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_host_socket::HostConnection;
use ams_ncm_types::ProgramLocation;
use ams_os::sync::{Mutex, MutexGuard};
use ams_pgl::EventObserver;
use ams_pm::{LaunchFlags, ProcessEvent, ProcessEventInfo};
use ams_results::{Error, Result, cs, ldr, pgl};
use bytemuck::bytes_of;

use crate::{Response, ResponseHeader};

const MAX_SUBSCRIBERS: usize = 2;

/// A connection that gets the events of all processes.
#[derive(Clone)]
#[doc(alias = "SocketInfo")]
struct Subscriber {
    /// The ID for the responses.
    id: u64,
    connection: Arc<dyn HostConnection>,
}

struct State {
    #[doc(alias = "SocketInfoManager")]
    subscribers: Vec<Subscriber>,
    /// The IDs of the processes that have started.
    #[doc(alias("ProgramInfo", "ProgramInfoManager"))]
    processes: Vec<u64>,
}

/// Sends responses to a computer, and tells it about processes.
pub struct Shell {
    state: Mutex<State>,
    /// Responses of different threads must not mix.
    send: Mutex<()>,
}

/// Keeps other threads from sending.
#[doc(alias = "MakeSendGuardBlock")]
pub struct SendGuard<'a>(
    #[expect(dead_code, reason = "only its lifetime counts")] MutexGuard<'a, ()>,
);

impl Shell {
    #[doc(alias = "InitializeShell")]
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                subscribers: Vec::new(),
                processes: Vec::new(),
            }),
            send: Mutex::new(()),
        }
    }

    /// Waits until this thread can send a response in several parts.
    ///
    /// The other functions that send do this themselves, so do not call them with the guard.
    pub fn lock_sending(&self) -> SendGuard<'_> {
        SendGuard(self.send.lock())
    }

    /// Sends a response.
    ///
    /// Nobody hears about an error. The next command of the connection fails then.
    pub fn send(&self, connection: &dyn HostConnection, id: u64, response: Response, body: &[u8]) {
        let header = ResponseHeader {
            id,
            response,
            body_size: body.len() as u32,
        };
        let message = [bytes_of(&header), body].concat();
        let _guard = self.lock_sending();
        connection.send_all(&message);
    }

    pub fn send_success(&self, connection: &dyn HostConnection, id: u64) {
        self.send(connection, id, Response::SUCCESS, &[]);
    }

    #[doc(alias = "SendErrorResult")]
    pub fn send_error(&self, connection: &dyn HostConnection, id: u64, error: Error) {
        self.send(connection, id, Response::ERROR, &error.raw().to_le_bytes());
    }

    /// Tells the computer about all processes from now on, with responses that have `id`.
    ///
    /// # Errors
    ///
    /// - [`cs::NO_SOCKET`], if the connection already gets them
    /// - [`cs::OUT_OF_RESOURCE`], if too many connections do
    #[doc(alias = "RegisterSocket")]
    pub fn subscribe(&self, connection: &Arc<dyn HostConnection>, id: u64) -> Result {
        let subscribers = &mut self.state.lock().subscribers;
        if (subscribers.iter()).any(|other| Arc::ptr_eq(&other.connection, connection)) {
            return Err(cs::NO_SOCKET);
        }
        if subscribers.len() >= MAX_SUBSCRIBERS {
            return Err(cs::OUT_OF_RESOURCE);
        }
        subscribers.push(Subscriber {
            id,
            connection: connection.clone(),
        });
        Ok(())
    }

    #[doc(alias = "UnregisterSocket")]
    pub fn unsubscribe(&self, connection: &Arc<dyn HostConnection>) {
        let subscribers = &mut self.state.lock().subscribers;
        subscribers.retain(|other| !Arc::ptr_eq(&other.connection, connection));
    }

    /// Follows the processes that `pgl` starts. A thread has to do this while the servers run.
    ///
    /// Only returns if the service fails.
    #[doc(alias("StartEventHandlerThread", "EventHandlerThread"))]
    pub fn follow_processes(&self, observer: &EventObserver) -> Result {
        let event = observer.shell_event()?;
        loop {
            event.wait();
            loop {
                match observer.shell_event_info() {
                    Ok(info) => self.handle_event(&info),
                    Err(error) if error.code() == pgl::NOT_AVAILABLE => break,
                    Err(error) => return Err(error),
                }
            }
        }
    }

    /// Tells the computer about an event of a process.
    #[doc(alias("ProcessExitEvent", "ProcessStartedEvent", "ProcessExceptionEvent"))]
    pub fn handle_event(&self, info: &ProcessEventInfo) {
        let process_id = info.process_id;
        let mut state = self.state.lock();
        let index = (state.processes.iter()).position(|&process| process == process_id);
        let (response, body) = match (info.process_event(), index) {
            (Some(ProcessEvent::STARTED), _) => {
                if index.is_none() {
                    state.processes.push(process_id);
                }
                (Response::PROGRAM_LAUNCHED, &process_id.to_le_bytes()[..])
            }
            (Some(ProcessEvent::EXITED), Some(index)) => {
                state.processes.swap_remove(index);
                (Response::PROGRAM_EXITED, &process_id.to_le_bytes()[..])
            }
            (Some(ProcessEvent::EXCEPTION), Some(_)) => (Response::JIT_DEBUG, &[][..]),
            _ => return,
        };
        let subscribers = state.subscribers.clone();
        drop(state);
        for Subscriber { id, connection } in subscribers {
            self.send(&*connection, id, response, body);
        }
    }
}

impl Default for Shell {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Shell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shell").finish_non_exhaustive()
    }
}

impl fmt::Debug for SendGuard<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SendGuard").finish_non_exhaustive()
    }
}

fn set_program_argument(
    loader: &ams_ldr::Shell,
    location: ProgramLocation,
    arguments: &[u8],
) -> Result {
    let program_id = location.program_id;
    match loader.set_program_argument(program_id, arguments) {
        // Other programs that did not start have left their arguments there.
        Err(error) if error.code() == ldr::ARGUMENT_COUNT_OVERFLOW => {
            loader.flush_arguments()?;
            loader.set_program_argument(program_id, arguments)
        }
        result => result,
    }
}

/// Starts a program with arguments and returns the ID of its process.
///
/// The program starts without its arguments if the loader does not take them.
pub fn launch_program(
    loader: &ams_ldr::Shell,
    launcher: &ams_pgl::Shell,
    location: ProgramLocation,
    arguments: &[u8],
    flags: LaunchFlags,
) -> Result<u64> {
    let _ = set_program_argument(loader, location, arguments);
    let flags = flags | LaunchFlags::SIGNAL_ON_EXIT;
    let result = launcher.launch_program(location, flags.bits(), ams_pgl::LaunchFlags::empty());
    // The next start of the program must not get these arguments.
    let _ = loader.set_program_argument(location.program_id, b"\0");
    result
}
