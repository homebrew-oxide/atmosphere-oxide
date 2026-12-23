// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! An interface with every kind of argument, and a server for it.

#![allow(dead_code)]

pub mod mitm;

use ams_os::Mutex;
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_results::{fs, sf};
use ams_sf::*;
use ams_svc_user::OwnedHandle;
use bytemuck::{Pod, Zeroable};

pub const PROCESS_ID: u64 = ams_svc_user::simulation::PROCESS_ID;

/// Makes a value live forever, like a static.
pub fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

pub fn spawn(name: &str, main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage = shared(ThreadStorage::<0x4000>::new());
    storage.spawn(&ThreadOptions::new(name, 16), main).unwrap()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct Range {
    pub offset: u64,
    pub size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct Path(pub [u8; 0x301]);

impl Path {
    pub fn new(path: &str) -> Self {
        let mut bytes = [0; 0x301];
        bytes[..path.len()].copy_from_slice(path.as_bytes());
        Self(bytes)
    }
}

values!(Range);

interface! {
    /// A counter that several clients can share.
    pub trait ICounter(0x1234_5678) => CounterClient {
        /// Adds to the counter and returns the new value.
        [0] fn add(&self, amount: u32) -> Result<u32>;
        /// Sets the counter back to zero.
        [1] fn reset(&self);
    }
}

interface! {
    pub trait IExample(0xCAFE_BABE) => ExampleClient {
        /// The values are not in the order of their alignment.
        [0] fn values(&self, a: u8, b: u64, c: bool, d: u32, e: Range, f: u16)
            -> Result<(bool, Range, u16, u64)>;
        [1] fn fail(&self) -> Result<u32>;
        [2] fn client(&self, client: ClientProcessId, value: u32) -> Result<(u64, u32)>;
        [3] fn applet(&self, id: AppletResourceUserId) -> Result<u64>;
        [4] fn reverse(&self, input: InBuffer<'_>, output: OutBuffer<'_>) -> Result<u64>;
        [5] fn reverse_pointer(&self, input: InPointerBuffer<'_>, output: OutPointerBuffer<'_>)
            -> Result<u64>;
        [6] fn reverse_auto(
            &self,
            input: InAutoSelectBuffer<'_>,
            mask: u8,
            output: OutAutoSelectBuffer<'_>,
        ) -> Result<u64>;
        [7] fn attributes(
            &self,
            input: InNonSecureBuffer<'_>,
            output: OutNonDeviceBuffer<'_>,
        ) -> Result;
        [8] fn sum(&self, input: InArray<'_, u32>, output: OutPointerArray<'_, u16>) -> Result<u32>;
        [9] fn path(&self, path: InStruct<'_, Path>, output: OutStruct<'_, Path>) -> Result<u32>;
        [10] fn take_handles(&self, first: CopyHandle, second: CopyHandle, value: u32)
            -> Result<(u32, bool, bool)>;
        [11] fn copy_handle(&self, keep: bool) -> Result<OutCopyHandle>;
        [12] fn move_handle(&self) -> Result<(OutMoveHandle, u64)>;
        [13] fn counter(&self, start: u32) -> Result<(u16, Object<dyn ICounter>)>;
        [14] fn no_counter(&self) -> Result<Option<Object<dyn ICounter>>>;
        [15] fn read_counter(&self, counter: Object<dyn ICounter>, value: u64) -> Result<u64>;
        [16, ..=V4_1_0] fn old(&self) -> Result<u32>;
        [16, V5_0_0..=V8_1_1] fn middle(&self, value: u32) -> Result<u32>;
        [16, V9_0_0..] fn new(&self, value: u64) -> Result<u64>;
        [17] fn context(&self) -> Result<u32>;
        [18] fn defer(&self, count: u32) -> Result<u32>;
        /// The IDs of the objects follow the byte without any padding.
        [19] fn add_counters(
            &self,
            flag: u8,
            first: Object<dyn ICounter>,
            second: Object<dyn ICounter>,
            output: OutPointerBuffer<'_>,
        ) -> Result<u32>;
    }
}

/// An interface with the commands of another one.
pub mod derived {
    use super::*;

    interface! {
        pub trait IDerived(0xD): ICounter => DerivedClient {
            [100] fn twice(&self) -> Result<u32>;
        }
    }
}

pub struct Counter(pub Mutex<u32>);

impl ICounter for Counter {
    fn add(&self, amount: u32) -> Result<u32> {
        let mut value = self.0.lock();
        *value = value.wrapping_add(amount);
        Ok(*value)
    }

    fn reset(&self) {
        *self.0.lock() = 0;
    }
}

impl derived::IDerived for Counter {
    fn twice(&self) -> Result<u32> {
        Ok(self.0.lock().wrapping_mul(2))
    }
}

pub static COUNTERS: ObjectPool<Counter, 8> = ObjectPool::new();

pub struct Example {
    pub kept: OwnedHandle,
    pub deferred: Mutex<u32>,
}

fn reverse(input: &[u8], mask: u8) -> Vec<u8> {
    input.iter().rev().map(|byte| byte ^ mask).collect()
}

fn read_all<M: Transfer>(buffer: &InBuffer<'_, M>) -> Vec<u8> {
    let mut bytes = vec![0; buffer.len()];
    assert_eq!(buffer.copy_to(&mut bytes), buffer.len());
    bytes
}

impl IExample for Example {
    fn values(
        &self,
        a: u8,
        b: u64,
        c: bool,
        d: u32,
        e: Range,
        f: u16,
    ) -> Result<(bool, Range, u16, u64)> {
        let values = [a.into(), b, d.into(), e.offset, e.size];
        let sum = values.into_iter().fold(0, u64::wrapping_add);
        Ok((!c, e, f.wrapping_add(1), sum))
    }

    fn fail(&self) -> Result<u32> {
        Err(fs::SD_CARD_NOT_PRESENT)
    }

    fn client(&self, client: ClientProcessId, value: u32) -> Result<(u64, u32)> {
        Ok((client.0, value.wrapping_add(1)))
    }

    fn applet(&self, id: AppletResourceUserId) -> Result<u64> {
        Ok(id.0)
    }

    fn reverse(&self, input: InBuffer<'_>, mut output: OutBuffer<'_>) -> Result<u64> {
        Ok(output.copy_from(&reverse(&read_all(&input), 0)) as u64)
    }

    fn reverse_pointer(
        &self,
        input: InPointerBuffer<'_>,
        mut output: OutPointerBuffer<'_>,
    ) -> Result<u64> {
        let bytes = reverse(input.as_slice(), 0);
        let size = bytes.len().min(output.len());
        output.as_mut_slice()[..size].copy_from_slice(&bytes[..size]);
        Ok(size as u64)
    }

    fn reverse_auto(
        &self,
        input: InAutoSelectBuffer<'_>,
        mask: u8,
        mut output: OutAutoSelectBuffer<'_>,
    ) -> Result<u64> {
        Ok(output.copy_from(&reverse(&read_all(&input), mask)) as u64)
    }

    fn attributes(
        &self,
        input: InNonSecureBuffer<'_>,
        mut output: OutNonDeviceBuffer<'_>,
    ) -> Result {
        output.fill(input.read::<u8>(0).unwrap_or(0));
        Ok(())
    }

    fn sum(&self, input: InArray<'_, u32>, mut output: OutPointerArray<'_, u16>) -> Result<u32> {
        for (index, value) in input.iter().enumerate() {
            output.set(index, &(value as u16));
        }
        Ok(input.iter().fold(0, u32::wrapping_add))
    }

    fn path(&self, path: InStruct<'_, Path>, mut output: OutStruct<'_, Path>) -> Result<u32> {
        let mut path = path.read();
        path.0.make_ascii_uppercase();
        output.write(&path);
        Ok(path.0.iter().position(|&byte| byte == 0).unwrap_or(0) as u32)
    }

    fn take_handles(
        &self,
        first: CopyHandle,
        second: CopyHandle,
        value: u32,
    ) -> Result<(u32, bool, bool)> {
        Ok((value, first.0.is_some(), second.0.is_some()))
    }

    fn copy_handle(&self, keep: bool) -> Result<OutCopyHandle> {
        if keep {
            return Ok(OutCopyHandle::Kept(self.kept.raw()));
        }
        let (_, readable) = ams_svc_user::create_event()?;
        Ok(readable.into())
    }

    fn move_handle(&self) -> Result<(OutMoveHandle, u64)> {
        let (_, readable) = ams_svc_user::create_event()?;
        Ok((readable.into(), 7))
    }

    fn counter(&self, start: u32) -> Result<(u16, Object<dyn ICounter>)> {
        let counter = COUNTERS
            .insert(Counter(Mutex::new(start)))
            .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
        Ok((3, counter))
    }

    fn no_counter(&self) -> Result<Option<Object<dyn ICounter>>> {
        Ok(None)
    }

    fn read_counter(&self, counter: Object<dyn ICounter>, value: u64) -> Result<u64> {
        Ok(value.wrapping_add(counter.add(0)?.into()))
    }

    fn add_counters(
        &self,
        flag: u8,
        first: Object<dyn ICounter>,
        second: Object<dyn ICounter>,
        mut output: OutPointerBuffer<'_>,
    ) -> Result<u32> {
        output.as_mut_slice().fill(flag);
        Ok(first.add(0)?.wrapping_add(second.add(0)?))
    }

    fn old(&self) -> Result<u32> {
        Ok(4)
    }

    fn middle(&self, value: u32) -> Result<u32> {
        Ok(value)
    }

    fn new(&self, value: u64) -> Result<u64> {
        Ok(value)
    }

    fn context(&self) -> Result<u32> {
        Ok(ams_os::thread::current().ipc_inline_context())
    }

    fn defer(&self, count: u32) -> Result<u32> {
        let mut deferred = self.deferred.lock();
        if *deferred < count {
            *deferred += 1;
            return Err(sf::REQUEST_DEFERRED_BY_USER);
        }
        Ok(core::mem::take(&mut *deferred))
    }
}

pub type Server = ServerManager<2, 8, 0x800, 2, 6>;

/// A server on its own threads, with a session for the test.
pub struct Fixture {
    pub server: &'static Server,
    threads: Vec<JoinHandle>,
}

pub fn example() -> Object<dyn IExample> {
    let (_, kept) = ams_svc_user::create_event().unwrap();
    Object::from_static(shared(Example {
        kept,
        deferred: Mutex::new(0),
    }))
}

impl Fixture {
    pub fn new(threads: usize) -> Self {
        let server: &'static Server = shared(Server::new());
        let threads = (0..threads).map(|_| spawn("server", || server.run()));
        Self {
            server,
            threads: threads.collect(),
        }
    }

    pub fn connect<I: ?Sized + Interface<Protocol = Cmif>>(&self, object: Object<I>) -> Session {
        Session::new(self.server.connect(object).unwrap()).unwrap()
    }

    pub fn stop(self) {
        self.server.request_stop();
        self.threads.into_iter().for_each(JoinHandle::join);
    }
}

/// Runs `test` with a client that has a session of its own.
pub fn with_client(test: impl FnOnce(&Fixture, ExampleClient<&Session>)) {
    ams_svc_user::simulation::run(|| {
        let fixture = Fixture::new(1);
        let session = fixture.connect(example());
        test(&fixture, ExampleClient::from(&session));
        drop(session);
        fixture.stop();
    });
}
