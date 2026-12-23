// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sessions and ports.

use core::mem;
use std::collections::VecDeque;
use std::vec::Vec;

use ams_results::{Result, svc};
use ams_svc::Handle;

use super::kernel::{Kernel, Object};
use super::message::{Mapping, Message, ReceiveError};

#[derive(Default)]
pub struct Session {
    /// The port that counts this session.
    port: Option<usize>,
    is_client_closed: bool,
    is_server_closed: bool,
    requests: VecDeque<Request>,
    /// The request that the server handles now.
    current: Option<Request>,
}

impl Session {
    pub fn is_signaled(&self) -> bool {
        self.is_client_closed || (self.current.is_none() && !self.requests.is_empty())
    }
}

pub struct Request {
    pub client: u32,
    pub message: Message,
    /// Signaled when the reply is there. Without it the client waits for the reply.
    event: Option<usize>,
    /// Memory of the client that the server sees.
    pub mappings: Vec<Mapping>,
}

pub struct Port {
    max_sessions: usize,
    sessions: usize,
    pending: VecDeque<usize>,
    /// Whether one of the ends is closed.
    pub is_closed: bool,
}

impl Port {
    pub fn has_pending_sessions(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn has_room(&self) -> bool {
        self.sessions < self.max_sessions
    }
}

impl Kernel {
    /// Creates a session and returns the handles of its server and its client.
    pub fn create_session(&mut self) -> (u32, u32) {
        self.sessions.push(Session::default());
        let session = self.sessions.len() - 1;
        let server = self.add_handle(Object::ServerSession(session));
        let client = self.add_handle(Object::ClientSession(session));
        (server, client)
    }

    pub fn send_request(
        &mut self,
        session: usize,
        message: Message,
        event: Option<usize>,
    ) -> Result {
        let client = self.running();
        let session_state = &mut self.sessions[session];
        if session_state.is_server_closed {
            return Err(svc::SESSION_CLOSED);
        }
        session_state.requests.push_back(Request {
            client,
            message,
            event,
            mappings: Vec::new(),
        });
        self.notify(Object::ServerSession(session));
        Ok(())
    }

    /// Sends a request and returns the handle of the event for the reply.
    pub fn send_async_request(&mut self, session: Handle, message: Message) -> Result<u32> {
        let Object::ClientSession(session) = self.object(session)? else {
            return Err(svc::INVALID_HANDLE);
        };
        let event = self.create_event(None);
        self.send_request(session, message, Some(event))?;
        Ok(self.add_handle(Object::ReadableEvent(event)))
    }

    /// Copies the next request to the message buffer of the server. Fails with `NOT_FOUND` if the
    /// server should wait again.
    pub fn receive_request(&mut self, session: usize, server: Message) -> Result {
        let state = &mut self.sessions[session];
        if state.is_client_closed {
            return Err(svc::SESSION_CLOSED);
        }
        if state.current.is_some() {
            return Err(svc::NOT_FOUND);
        }
        let mut request = state.requests.pop_front().ok_or(svc::NOT_FOUND)?;
        let Err(ReceiveError {
            error,
            is_receive_list_broken,
        }) = self.receive_message(&mut request, server)
        else {
            self.sessions[session].current = Some(request);
            return Ok(());
        };
        self.notify(Object::ServerSession(session));
        self.finish_request(request, Err(error));
        Err(match is_receive_list_broken {
            true => svc::RECEIVE_LIST_BROKEN,
            false => svc::NOT_FOUND,
        })
    }

    /// Answers the current request with the message of the server.
    pub fn reply(&mut self, session: Handle, server: Message) -> Result {
        let Object::ServerSession(session) = self.object(session)? else {
            return Err(svc::INVALID_HANDLE);
        };
        let state = &mut self.sessions[session];
        let is_closed = state.is_client_closed;
        let request = state.current.take().ok_or(svc::INVALID_STATE)?;
        self.notify(Object::ServerSession(session));
        let (result, client_result) = if !is_closed {
            // The client gets the error of a bad reply, not the server.
            (Ok(()), self.send_message(&request, server))
        } else {
            match self.close_moved_handles(server) {
                Ok(()) => (Err(svc::SESSION_CLOSED), Err(svc::SESSION_CLOSED)),
                Err(error) => (Ok(()), Err(error)),
            }
        };
        self.finish_request(request, client_result);
        result
    }

    /// Tells the client that its request is done.
    fn finish_request(&mut self, request: Request, result: Result) {
        match request.event {
            Some(event) => {
                if result.is_err() {
                    request.message.buffer().set_async_result(result);
                }
                self.signal(event);
            }
            None => self.wake(request.client, result.map(|()| 0)),
        }
    }

    pub fn on_server_session_closed(&mut self, session: usize) {
        let state = &mut self.sessions[session];
        state.is_server_closed = true;
        let queued = mem::take(&mut state.requests);
        for request in state.current.take().into_iter().chain(queued) {
            self.finish_request(request, Err(svc::SESSION_CLOSED));
        }
        self.on_end_closed(session);
    }

    pub fn on_client_session_closed(&mut self, session: usize) {
        let state = &mut self.sessions[session];
        state.is_client_closed = true;
        // The server still replies to the current request. All of them are asynchronous.
        for request in mem::take(&mut state.requests) {
            self.finish_request(request, Err(svc::SESSION_CLOSED));
        }
        self.notify(Object::ServerSession(session));
        self.on_end_closed(session);
    }

    /// Makes room in the port when both ends of a session are closed.
    fn on_end_closed(&mut self, session: usize) {
        let session = &self.sessions[session];
        if let Some(port) = session.port
            && session.is_client_closed
            && session.is_server_closed
        {
            self.ports[port].sessions -= 1;
            self.notify(Object::ClientPort(port));
        }
    }

    fn add_port(&mut self, max_sessions: i32) -> Result<usize> {
        if max_sessions <= 0 {
            return Err(svc::OUT_OF_RANGE);
        }
        self.ports.push(Port {
            max_sessions: max_sessions as usize,
            sessions: 0,
            pending: VecDeque::new(),
            is_closed: false,
        });
        Ok(self.ports.len() - 1)
    }

    /// Creates a port and returns the handles of its server and its client.
    pub fn create_port(&mut self, max_sessions: i32) -> Result<(u32, u32)> {
        let port = self.add_port(max_sessions)?;
        let client = self.add_handle(Object::ClientPort(port));
        let server = self.add_handle(Object::ServerPort(port));
        Ok((server, client))
    }

    /// Creates a port with a name and returns the handle of its server.
    pub fn create_named_port(&mut self, name: &[u8], max_sessions: i32) -> Result<u32> {
        let port = self.add_port(max_sessions)?;
        if self.port_names.contains_key(name) {
            return Err(svc::INVALID_STATE);
        }
        self.port_names.insert(name.to_vec(), port);
        self.acquire(Object::ClientPort(port));
        Ok(self.add_handle(Object::ServerPort(port)))
    }

    pub fn remove_port_name(&mut self, name: &[u8]) -> Result {
        let port = self.port_names.remove(name).ok_or(svc::NOT_FOUND)?;
        self.release(Object::ClientPort(port));
        Ok(())
    }

    /// Connects to a port and returns the handle of the client.
    pub fn connect(&mut self, port: usize) -> Result<u32> {
        let state = &mut self.ports[port];
        if !state.has_room() {
            return Err(svc::OUT_OF_SESSIONS);
        }
        if state.is_closed {
            return Err(svc::PORT_CLOSED);
        }
        state.sessions += 1;
        self.sessions.push(Session {
            port: Some(port),
            ..Session::default()
        });
        let session = self.sessions.len() - 1;
        self.acquire(Object::ServerSession(session));
        self.ports[port].pending.push_back(session);
        self.notify(Object::ServerPort(port));
        Ok(self.add_handle(Object::ClientSession(session)))
    }

    pub fn accept_session(&mut self, port: Handle) -> Result<u32> {
        let Object::ServerPort(port) = self.object(port)? else {
            return Err(svc::INVALID_HANDLE);
        };
        let session = self.ports[port].pending.pop_front();
        let session = Object::ServerSession(session.ok_or(svc::NOT_FOUND)?);
        let handle = self.add_handle(session);
        self.release(session);
        Ok(handle)
    }

    pub fn on_server_port_closed(&mut self, port: usize) {
        self.ports[port].is_closed = true;
        for session in mem::take(&mut self.ports[port].pending) {
            self.release(Object::ServerSession(session));
        }
    }
}
