// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Requests to a server for TIPC.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ams_os::Mutex;
use ams_os::thread::JoinHandle;
use ams_results::{fs, svc, tipc};
use ams_sf::*;
use ams_svc::Handle;
use ams_svc::ipc::{MessageBuffer, MessageCounts, MessageHeader};
use ams_svc_user::{
    OwnedHandle, connect_to_port, create_event, create_port, send_sync_request, simulation,
    with_thread_local_region,
};

use common::{PROCESS_ID, shared, spawn};

type Name = [u8; 8];

tipc_interface! {
    pub trait IDirectory => DirectoryClient {
        [0] fn register(&self, client: ClientProcessId) -> Result;
        /// Waits until the name is there.
        [1] fn wait(&self, name: Name) -> Result<u32>;
        [2] fn publish(&self, name: Name, value: u32, is_public: bool) -> Result<(bool, u32)>;
        [3] fn copy(&self, value: u64, input: InBuffer<'_>, output: OutBuffer<'_>) -> Result<u64>;
        [4] fn handles(&self, name: Name) -> Result<(OutMoveHandle, u32, OutMoveHandle)>;
        [5] fn fail(&self) -> Result<u32>;
        [6] fn nothing(&self);
        [7, V12_0_0..] fn new(&self) -> Result;
        [65000] fn far(&self) -> Result<OutCopyHandle>;
    }
}

type Server = TipcServer<2, 4, 0x10>;

#[derive(Default)]
struct Directory {
    entries: Mutex<Vec<(Name, u32)>>,
    server: Option<&'static Server>,
}

impl IDirectory for Directory {
    fn register(&self, client: ClientProcessId) -> Result {
        assert_eq!(client.0, PROCESS_ID);
        Ok(())
    }

    fn wait(&self, name: Name) -> Result<u32> {
        let entries = self.entries.lock();
        let entry = entries.iter().find(|entry| entry.0 == name);
        entry.map(|entry| entry.1).ok_or(tipc::REQUEST_DEFERRED)
    }

    fn publish(&self, name: Name, value: u32, is_public: bool) -> Result<(bool, u32)> {
        self.entries.lock().push((name, value));
        if let Some(server) = self.server {
            server.resume_deferred();
        }
        Ok((!is_public, value + 1))
    }

    fn copy(&self, value: u64, input: InBuffer<'_>, mut output: OutBuffer<'_>) -> Result<u64> {
        let mut bytes = vec![0; input.len()];
        input.copy_to(&mut bytes);
        Ok(output.copy_from(&bytes) as u64 + value)
    }

    fn handles(&self, name: Name) -> Result<(OutMoveHandle, u32, OutMoveHandle)> {
        let (writable, readable) = ams_svc_user::create_event()?;
        Ok((writable.into(), name[0].into(), readable.into()))
    }

    fn fail(&self) -> Result<u32> {
        Err(fs::SD_CARD_NOT_PRESENT)
    }

    fn nothing(&self) {}

    fn new(&self) -> Result {
        Ok(())
    }

    fn far(&self) -> Result<OutCopyHandle> {
        Ok(ams_svc_user::create_event()?.1.into())
    }
}

fn start() -> (&'static Server, Object<dyn IDirectory>, [JoinHandle; 2]) {
    let server: &'static Server = shared(Server::new());
    let directory = Object::<dyn IDirectory>::from_static(shared(Directory {
        server: Some(server),
        ..Directory::default()
    }));
    let threads = [0, 1].map(|worker| spawn("tipc", move || server.run(worker)));
    (server, directory, threads)
}

fn stop(server: &Server, threads: [JoinHandle; 2]) {
    server.request_stop();
    threads.into_iter().for_each(JoinHandle::join);
}

fn client(session: ams_svc_user::OwnedHandle) -> DirectoryClient<TipcSession> {
    TipcSession::new(session).into()
}

#[test]
fn passes_every_kind_of_argument() {
    simulation::run(|| {
        let (server, directory, threads) = start();
        let client = client(server.connect(directory).unwrap());
        assert_eq!(client.register(SendProcessId), Ok(()));
        assert_eq!(client.publish(*b"abcdefgh", 6, true), Ok((false, 7)));
        assert_eq!(client.wait(*b"abcdefgh"), Ok(6));
        let mut output = [0; 5];
        assert_eq!(client.copy(1 << 40, b"hello", &mut output), Ok(1 << 40 | 5));
        assert_eq!(&output, b"hello");
        let handles = simulation::open_handles();
        let (first, value, second) = client.handles([9; 8]).unwrap();
        assert_eq!(value, 9);
        assert!(first.is_some() && second.is_some());
        assert!(client.far().unwrap().is_some());
        drop((first, second));
        assert_eq!(simulation::open_handles(), handles);
        assert_eq!(client.fail(), Err(fs::SD_CARD_NOT_PRESENT));
        assert_eq!(client.nothing(), Ok(()));
        drop(client);
        stop(server, threads);
    });
}

#[test]
fn defers_requests_until_they_can_go_on() {
    for seed in 0..20 {
        simulation::run_shuffled(seed, || {
            let (server, directory, threads) = start();
            let sum = Arc::new(AtomicU32::new(0));
            let waiting = [1, 2, 3].map(|index: u8| {
                let client = client(server.connect(directory.clone()).unwrap());
                let sum = sum.clone();
                spawn("client", move || {
                    sum.fetch_add(client.wait([index; 8]).unwrap(), Ordering::Relaxed);
                })
            });
            let client = client(server.connect(directory).unwrap());
            for index in [3, 1, 2] {
                client
                    .publish([index; 8], 10_u32.pow(index.into()), false)
                    .unwrap();
            }
            waiting.into_iter().for_each(JoinHandle::join);
            assert_eq!(sum.load(Ordering::Relaxed), 1110);
            drop(client);
            stop(server, threads);
        });
    }
}

#[test]
fn accepts_clients_on_the_least_busy_thread() {
    simulation::run(|| {
        let (server, directory, threads) = start();
        let (port, client_port) = create_port(16, false, None).unwrap();
        server.register_object(1, port, directory);
        // Together the threads have eight places, although only one has the port.
        let clients: Vec<_> = (0..8)
            .map(|_| client(connect_to_port(client_port.raw()).unwrap()))
            .collect();
        for client in &clients {
            assert_eq!(client.nothing(), Ok(()));
        }
        drop(clients);
        assert_eq!(
            client(connect_to_port(client_port.raw()).unwrap()).nothing(),
            Ok(())
        );
        stop(server, threads);
    });
}

/// There is no reply to a request without the right form, so the session closes.
#[test]
fn closes_sessions_after_wrong_requests() {
    tipc_interface! {
        trait IOther => OtherClient {
            [2] fn publish(&self, name: Name) -> Result;
            [3] fn copy(&self, value: u64, first: InBuffer<'_>, second: InBuffer<'_>) -> Result<u64>;
            [99] fn unknown(&self) -> Result;
        }
    }

    simulation::run(|| {
        let (server, directory, threads) = start();
        let connect = || -> OtherClient<_> {
            TipcSession::new(server.connect(directory.clone()).unwrap()).into()
        };
        assert_eq!(connect().publish([0; 8]), Err(svc::SESSION_CLOSED));
        assert_eq!(connect().copy(0, b"a", b"b"), Err(svc::SESSION_CLOSED));
        assert_eq!(connect().unknown(), Err(svc::SESSION_CLOSED));
        stop(server, threads);
    });
}

#[test]
fn passes_unknown_requests_to_the_fallback() {
    const RAW_WORD: usize = 2;

    /// Makes a request with one number and returns the number of the reply.
    fn send(session: &OwnedHandle, tag: u16, value: u32) -> Result<u32> {
        let counts = MessageCounts {
            raw: 1,
            ..MessageCounts::default()
        };
        with_thread_local_region(|region| {
            let message = region.message_buffer();
            message.set_header(MessageHeader::new(tag, false, counts));
            message.set_u32(RAW_WORD, value);
        });
        // SAFETY: The message refers to no memory.
        #[allow(unsafe_code)]
        unsafe { send_sync_request(session.raw()) }?;
        Ok(with_thread_local_region(|region| {
            region.message_buffer().get_u32(RAW_WORD)
        }))
    }

    /// Doubles small numbers and waits with others until the directory has an entry.
    fn answer(object: &AnyObject<Tipc>, message: MessageBuffer<'_>) -> Result<Option<OwnedHandle>> {
        let directory = object.downcast_ref::<dyn IDirectory>().unwrap();
        let value = match (message.header().tag(), message.get_u32(RAW_WORD)) {
            (4, value @ ..10) => value * 2,
            (4, _) => directory.wait([1; 8])?,
            _ => return Err(tipc::INVALID_METHOD),
        };
        message.set_u32(RAW_WORD, value);
        Ok(None)
    }

    simulation::run(|| {
        let server: &'static Server = shared(Server::with_fallback(answer));
        let directory = Object::<dyn IDirectory>::from_static(shared(Directory {
            server: Some(server),
            ..Directory::default()
        }));
        let threads = [0, 1].map(|worker| spawn("tipc", move || server.run(worker)));
        let session = server.connect(directory.clone()).unwrap();
        assert_eq!(send(&session, 4, 9), Ok(18));
        let waiting = spawn("client", move || {
            assert_eq!(send(&session, 4, 10), Ok(77));
            assert_eq!(send(&session, 5, 1), Err(svc::SESSION_CLOSED));
        });
        let client = client(server.connect(directory).unwrap());
        assert_eq!(client.publish([1; 8], 77, false), Ok((true, 78)));
        waiting.join();
        drop(client);
        stop(server, threads);
    });
}

/// A fallback is safe code, so it cannot send memory or handles that it does not own.
#[test]
fn checks_the_replies_of_the_fallback() {
    const NUMBER: u32 = 7;
    /// Stands for a handle or an address of something else in the program.
    static FOREIGN: AtomicU32 = AtomicU32::new(0);

    /// Returns the reply for a tag, and whether the client gets a handle.
    fn reply(tag: u16) -> ([u32; 6], bool) {
        let foreign = FOREIGN.load(Ordering::Relaxed);
        match tag {
            // One place for a moved handle.
            4 => ([0, 0x8000_0001, 1 << 5, foreign, NUMBER, 0], false),
            5 => ([0, 0x8000_0001, 1 << 5, foreign, NUMBER, 0], true),
            // No place, a copied handle and two moved ones.
            6 => ([0, 1, NUMBER, 0, 0, 0], true),
            7 => ([0, 0x8000_0001, 1 << 1, foreign, NUMBER, 0], false),
            8 => ([0, 0x8000_0001, 2 << 5, foreign, foreign, NUMBER], true),
            // Every kind of buffer.
            9 => ([1 << 16, 1, 0x10_0000, foreign, NUMBER, 0], false),
            10 => ([1 << 20, 1, 0x10, foreign, 0, NUMBER], false),
            11 => ([1 << 24, 1, 0x10, foreign, 0, NUMBER], false),
            12 => ([1 << 28, 1, 0x10, foreign, 0, NUMBER], false),
            _ => ([0, 1 | 2 << 10, NUMBER, foreign, 0x10_0000, 0], false),
        }
    }

    fn answer(_: &AnyObject<Tipc>, message: MessageBuffer<'_>) -> Result<Option<OwnedHandle>> {
        let (words, has_handle) = reply(message.header().tag());
        message.write(0, &words);
        Ok(has_handle.then(|| create_event().unwrap().0))
    }

    simulation::run(|| {
        let server: &'static Server = shared(Server::with_fallback(answer));
        let directory = Object::<dyn IDirectory>::from_static(shared(Directory::default()));
        let threads = [0, 1].map(|worker| spawn("tipc", move || server.run(worker)));
        let foreign = create_event().unwrap();
        FOREIGN.store(foreign.0.raw().0, Ordering::Relaxed);
        let handles = simulation::open_handles();
        for tag in 4..14 {
            let session = server.connect(directory.clone()).unwrap();
            with_thread_local_region(|region| {
                region.message_buffer().write(0, &[tag, 0]);
            });
            // SAFETY: The message refers to no memory.
            #[allow(unsafe_code)]
            let result = unsafe { send_sync_request(session.raw()) };
            let [handle, number] = with_thread_local_region(|region| {
                [3, 4].map(|index| region.message_buffer().get_u32(index))
            });
            match tag {
                4 => assert_eq!((result, handle, number), (Ok(()), 0, NUMBER)),
                5 => {
                    assert_eq!((result, number), (Ok(()), NUMBER));
                    assert_ne!(handle, foreign.0.raw().0);
                    // SAFETY: The handle comes from the reply.
                    #[allow(unsafe_code)]
                    drop(unsafe { OwnedHandle::from_raw(Handle(handle)) });
                }
                _ => assert_eq!(result, Err(svc::SESSION_CLOSED), "tag {tag}"),
            }
            drop(session);
            ams_svc_user::sleep_thread(1);
            assert_eq!(simulation::open_handles(), handles, "tag {tag}");
        }
        stop(server, threads);
    });
}
