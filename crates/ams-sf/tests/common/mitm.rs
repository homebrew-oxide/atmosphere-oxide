// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A server between the example and its clients.

use ams_results::sm::mitm::SHOULD_FORWARD_TO_SESSION;
use ams_svc_user::{connect_to_port, create_port};

use super::*;

/// The process ID that the server has for its client. The kernel says [`PROCESS_ID`].
pub const CLIENT_ID: u64 = 0x99;

mitm_interface! {
    /// Some commands of [`IExample`].
    pub trait ISpy(0xCAFE_BABE) => SpyClient {
        [0] fn values(&self, a: u8, b: u64, c: bool, d: u32, e: Range, f: u16)
            -> Result<(bool, Range, u16, u64)>;
        [2] fn client(&self, client: ClientProcessId, value: u32) -> Result<(u64, u32)>;
        [6] fn reverse_auto(
            &self,
            input: InAutoSelectBuffer<'_>,
            mask: u8,
            output: OutAutoSelectBuffer<'_>,
        ) -> Result<u64>;
        [10] fn take_handles(&self, first: CopyHandle, second: CopyHandle, value: u32)
            -> Result<(u32, bool, bool)>;
        [13] fn counter(&self, start: u32) -> Result<(u16, ObjectWithId<dyn ICounter>)>;
    }
}

pub struct Spy(Object<ForwardSession>);

/// Counts twice as fast as the real one, which it keeps.
struct FastCounter(CounterClient<ForwardObject>);

impl ICounter for FastCounter {
    fn add(&self, amount: u32) -> Result<u32> {
        self.0.add(amount.wrapping_mul(2))
    }

    fn reset(&self) {
        let _ = self.0.reset();
    }
}

impl ISpy for Spy {
    fn values(
        &self,
        a: u8,
        _b: u64,
        c: bool,
        _d: u32,
        e: Range,
        f: u16,
    ) -> Result<(bool, Range, u16, u64)> {
        match a {
            0xFF => Ok((c, e, f, 0xFF)),
            _ => Err(SHOULD_FORWARD_TO_SESSION),
        }
    }

    fn client(&self, client: ClientProcessId, value: u32) -> Result<(u64, u32)> {
        assert_eq!(client.0, PROCESS_ID);
        ExampleClient::from(self.0.clone()).client(SendProcessId, value)
    }

    fn reverse_auto(
        &self,
        input: InAutoSelectBuffer<'_>,
        mask: u8,
        mut output: OutAutoSelectBuffer<'_>,
    ) -> Result<u64> {
        if mask != 0x55 {
            return Err(SHOULD_FORWARD_TO_SESSION);
        }
        output.fill(0x55);
        Ok(input.len() as u64)
    }

    fn take_handles(&self, _: CopyHandle, _: CopyHandle, _: u32) -> Result<(u32, bool, bool)> {
        Err(SHOULD_FORWARD_TO_SESSION)
    }

    fn counter(&self, start: u32) -> Result<(u16, ObjectWithId<dyn ICounter>)> {
        if start == 0 {
            return Err(SHOULD_FORWARD_TO_SESSION);
        }
        let (value, counter) = ExampleClient::from(self.0.clone()).counter(start)?;
        let counter = counter.ok_or(SHOULD_FORWARD_TO_SESSION)?;
        let id = counter.connection().object_id();
        let counter = FAST_COUNTERS
            .insert(FastCounter(counter))
            .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
        Ok((value + 1, ObjectWithId(counter, id)))
    }
}

static FAST_COUNTERS: ObjectPool<FastCounter, 16> = ObjectPool::new();
static SPIES: ObjectPool<Spy, 16> = ObjectPool::new();
static FORWARDS: ObjectPool<ForwardSession, 32> = ObjectPool::new();
static REAL: Mutex<Option<OwnedHandle>> = Mutex::new(None);

/// Does the part of the service manager, which knows the real service and the client.
pub fn accept() -> Result<(AnyObject<Cmif>, Object<ForwardSession>)> {
    let session = connect_to_port(REAL.lock().as_ref().unwrap().raw())?;
    let full = sf::hipc::OUT_OF_SESSION_MEMORY;
    let forward = ForwardSession::new(&FORWARDS, Session::new(session)?, CLIENT_ID).ok_or(full)?;
    let spy: Object<dyn ISpy> = SPIES.insert(Spy(forward.clone())).ok_or(full)?;
    Ok((spy.into(), forward))
}

/// The example, a server in front of it, and the port of that one.
pub struct MitmFixture {
    pub server: &'static Server,
    pub real: &'static Server,
    port: OwnedHandle,
    threads: Vec<JoinHandle>,
}

impl MitmFixture {
    pub fn new() -> Self {
        let real: &'static Server = shared(Server::new());
        let (port, client) = create_port(16, false, None).unwrap();
        real.register_object(port, example());
        *REAL.lock() = Some(client);
        let server: &'static Server = shared(Server::new());
        let (port, client) = create_port(16, false, None).unwrap();
        server.register_mitm(port, accept);
        let run = |server: &'static Server| {
            move || {
                while let Some(signaled) = server.wait_signaled() {
                    if let Some(request) = server.process(signaled).unwrap() {
                        server.abandon(request);
                    }
                }
            }
        };
        let threads = [("real", real), ("spy", server)].map(|(name, it)| spawn(name, run(it)));
        Self {
            server,
            real,
            port: client,
            threads: threads.into(),
        }
    }

    pub fn connect(&self) -> OwnedHandle {
        connect_to_port(self.port.raw()).unwrap()
    }

    /// Checks that nothing of a closed session is left, and ends the servers.
    pub fn stop(self) {
        ams_svc_user::sleep_thread(1);
        assert_eq!(
            (SPIES.len(), FORWARDS.len(), FAST_COUNTERS.len()),
            (0, 0, 0)
        );
        assert_eq!(COUNTERS.len(), 0);
        self.server.request_stop();
        self.real.request_stop();
        self.threads.into_iter().for_each(JoinHandle::join);
        *REAL.lock() = None;
    }
}
