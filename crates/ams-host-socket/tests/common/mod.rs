// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A computer that connects to ports, for the tests of several crates.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::Arc;

use ams_host_socket::{HostConnection, HostListener, HostSockets};
use ams_os::{ConditionVariable, Mutex};

/// A value that threads can wait for.
#[derive(Default)]
struct Shared<T> {
    value: Mutex<T>,
    changed: ConditionVariable,
}

impl<T> Shared<T> {
    fn change<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let result = f(&mut self.value.lock());
        self.changed.notify_all();
        result
    }

    /// Calls `f` until it returns something.
    fn wait_for<R>(&self, mut f: impl FnMut(&mut T) -> Option<R>) -> R {
        let mut value = self.value.lock();
        loop {
            if let Some(result) = f(&mut value) {
                drop(value);
                self.changed.notify_all();
                return result;
            }
            self.changed.wait(&mut value);
        }
    }
}

#[derive(Default)]
struct Port {
    name: String,
    is_listening: bool,
    waiting: VecDeque<ModuleSocket>,
}

#[derive(Default)]
struct Ports {
    open: Vec<Port>,
    /// How many times nobody can open a port.
    failures: usize,
}

/// The computer.
#[derive(Clone, Default)]
pub struct Computer(Arc<Shared<Ports>>);

impl Computer {
    /// Lets the next calls to open a port fail.
    pub fn fail(&self, count: usize) {
        self.0.change(|ports| ports.failures = count);
    }

    /// Closes a port, as if the cable was pulled out. Connections stay open.
    pub fn close_port(&self, name: &str) {
        self.0
            .change(|ports| ports.open.retain(|port| port.name != name));
    }

    /// Waits for the port and connects to it.
    pub fn connect(&self, name: &str) -> ComputerSocket {
        let connection = Arc::new(Connection::default());
        self.0.wait_for(|ports| {
            let port = ports.open.iter_mut();
            let port = port
                .into_iter()
                .find(|port| port.name == name && port.is_listening)?;
            port.waiting.push_back(ModuleSocket(connection.clone()));
            Some(())
        });
        ComputerSocket(connection)
    }
}

impl HostSockets for Computer {
    fn bind(&self, name: &str) -> Option<Arc<dyn HostListener>> {
        self.0.change(|ports| {
            if ports.failures > 0 {
                ports.failures -= 1;
                return None;
            }
            assert!(ports.open.iter().all(|port| port.name != name));
            ports.open.push(Port {
                name: name.to_owned(),
                ..Port::default()
            });
            Some(())
        })?;
        Some(Arc::new(Listener {
            computer: self.clone(),
            name: name.to_owned(),
        }))
    }
}

struct Listener {
    computer: Computer,
    name: String,
}

impl HostListener for Listener {
    fn listen(&self) -> bool {
        self.computer.0.change(|ports| {
            let port = ports.open.iter_mut().find(|port| port.name == self.name);
            port.map(|port| port.is_listening = true).is_some()
        })
    }

    fn accept(&self) -> Option<Arc<dyn HostConnection>> {
        self.computer.0.wait_for(|ports| {
            match ports.open.iter_mut().find(|port| port.name == self.name) {
                Some(port) => port.waiting.pop_front().map(|connection| {
                    let connection: Arc<dyn HostConnection> = Arc::new(connection);
                    Some(connection)
                }),
                None => Some(None),
            }
        })
    }

    fn close(&self) {
        self.computer.close_port(&self.name);
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Default)]
struct Data {
    to_module: VecDeque<u8>,
    to_computer: VecDeque<u8>,
    is_closed: bool,
}

#[derive(Default)]
struct Connection(Shared<Data>);

/// The most bytes that one call sends, so that callers have to go on with the rest.
const MAX_SEND_SIZE: usize = 1000;

/// The end of a connection at the module.
struct ModuleSocket(Arc<Connection>);

impl HostConnection for ModuleSocket {
    fn send(&self, data: &[u8]) -> Option<usize> {
        let size = data.len().min(MAX_SEND_SIZE);
        self.0.0.change(|connection| {
            if connection.is_closed {
                return None;
            }
            connection.to_computer.extend(&data[..size]);
            Some(size)
        })
    }

    fn receive(&self, buffer: &mut [u8]) -> Option<usize> {
        self.0.0.wait_for(|connection| {
            if connection.to_module.is_empty() {
                return connection.is_closed.then_some(Some(0));
            }
            let size = buffer.len().min(connection.to_module.len());
            for (target, byte) in buffer.iter_mut().zip(connection.to_module.drain(..size)) {
                *target = byte;
            }
            Some(Some(size))
        })
    }

    fn shut_down(&self) {
        self.0.0.change(|connection| connection.is_closed = true);
    }
}

impl Drop for ModuleSocket {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// The end of a connection at the computer.
pub struct ComputerSocket(Arc<Connection>);

impl ComputerSocket {
    pub fn send(&self, data: &[u8]) {
        self.0
            .0
            .change(|connection| connection.to_module.extend(data));
    }

    /// Waits for this many bytes. Returns less at the end of the connection.
    pub fn receive(&self, size: usize) -> Vec<u8> {
        self.0.0.wait_for(|connection| {
            let data = &mut connection.to_computer;
            if data.len() < size && !connection.is_closed {
                return None;
            }
            let size = size.min(data.len());
            Some(data.drain(..size).collect())
        })
    }

    pub fn close(&self) {
        self.0.0.change(|connection| connection.is_closed = true);
    }

    /// Returns whether the module or the computer ended the connection.
    pub fn is_closed(&self) -> bool {
        self.0.0.value.lock().is_closed
    }
}

impl Drop for ComputerSocket {
    fn drop(&mut self) {
        self.close();
    }
}
