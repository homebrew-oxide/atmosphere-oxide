// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Calls to a computer that a script plays.

use ams_htc::rpc::*;
use ams_htclow::{ChannelKey, ChannelState, DriverType, Manager};
use ams_htclow_mock::*;
use ams_os::thread::JoinHandle;
use ams_os::{ClearMode, Event, KernelEvent, Mutex};
use ams_results::{Error, htc, htcs};
use ams_svc_user::simulation::{run, run_shuffled};

const OTHERS: [ChannelKey; 3] = [HTCFS, HTCMISC_CLIENT, HTCMISC_SERVER];

/// A client on the channel of the sockets, with a thread that keeps it connected.
struct Fixture {
    manager: &'static Manager,
    host: &'static Host,
    client: &'static RpcClient,
    cancel: &'static Event,
    changes: &'static Mutex<Vec<bool>>,
    thread: JoinHandle,
}

impl Fixture {
    fn new(
        manager: &'static Manager,
        tasks: &'static TaskTable,
        memory: &'static RpcMemory,
    ) -> Self {
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        let client = shared(RpcClient::new(manager, HTCS, tasks, memory));
        let cancel = shared(Event::new(false, ClearMode::Manual));
        let changes = shared(Mutex::new(Vec::new()));
        let thread = spawn(|| {
            client.run(cancel, |is_connected| changes.lock().push(is_connected));
        });
        Self {
            manager,
            host,
            client,
            cancel,
            changes,
            thread,
        }
    }

    fn connect(&self) -> Computer {
        let computer = Computer::connect(self.manager, self.host, &OTHERS);
        while self.changes.lock().last() != Some(&true) {
            settle();
        }
        computer
    }

    fn close(self) {
        self.cancel.signal();
        self.thread.join();
        self.manager.close_driver();
    }
}

macro_rules! fixture {
    () => {{
        static TASKS: TaskTable = TaskTable::new();
        static MEMORY: RpcMemory = RpcMemory::new();
        Fixture::new(manager!(), &TASKS, &MEMORY)
    }};
}

const ECHO: Request = Request {
    protocol: 5,
    version: 4,
    kind: 40,
    body_size: 0,
    max_response_size: 0,
    event: TaskEvent::None,
    sockets: Sockets::None,
    outlives_sockets: false,
    notifies_cancellation: false,
};

fn empty(client: &RpcClient, request: &Request) -> Result<u32, Error> {
    client.begin(request, |_, _| Ok([0; 5]))
}

fn end(client: &RpcClient, id: u32) -> Result<i64, Error> {
    client.end(id, ECHO.kind, |response| Ok(response.params[0]))
}

#[test]
fn answers_come_in_any_order() {
    for seed in 0..20 {
        run_shuffled(seed, || {
            let fixture = fixture!();
            let client = fixture.client;
            let mut computer = fixture.connect();
            let request = Request {
                body_size: 3,
                max_response_size: 5,
                event: TaskEvent::Unlimited,
                ..ECHO
            };
            let ids = [b"abc", b"def"].map(|text| {
                client
                    .begin(&request, |id, body| {
                        body.copy_from_slice(text);
                        Ok([id.into(), 1, 2, 3, -4])
                    })
                    .unwrap()
            });
            let events = ids.map(|id| {
                let event = client.take_event(id).unwrap();
                assert_eq!(client.take_event(id).unwrap_err(), htc::INVALID_TASK_ID);
                KernelEvent::from_handles(Some(event), None, ClearMode::Manual)
            });

            let calls = ids.map(|_| computer.next_call(HTCS));
            for (call, id) in calls.iter().zip(ids) {
                assert_eq!(
                    (call.protocol, call.version, call.category, call.kind),
                    (5, 4, Rpc::REQUEST, 40)
                );
                assert_eq!((call.task_id, call.params), (id, [id.into(), 1, 2, 3, -4]));
            }
            assert_eq!(
                (&calls[0].body[..], &calls[1].body[..]),
                (&b"abc"[..], &b"def"[..])
            );
            assert_eq!(client.state(ids[0]), Some(TaskState::Started));
            assert_eq!(end(client, ids[0]), Err(htc::TASK_NOT_COMPLETED));

            computer.send(HTCS, &calls[1].answer(&[7, 8, 9], b"secon"));
            events[1].wait();
            assert!(!events[0].try_wait());
            assert_eq!(client.wait(ids[1]), Some(TaskState::Completed));
            let read = |response: Response<'_>| {
                assert_eq!(response.version, 4);
                assert_eq!(response.params, [7, 8, 9, 0, 0]);
                assert_eq!(response.request_params, [ids[1].into(), 1, 2, 3, -4]);
                assert_eq!(
                    (response.request, response.body),
                    (&b"def"[..], Ok(&b"secon"[..]))
                );
                Ok(())
            };
            assert_eq!(client.end(ids[1], 41, read), Err(htc::INVALID_TASK_ID));
            client
                .peek(ids[1], 40, |response| read(response).unwrap())
                .unwrap();
            client.end(ids[1], 40, read).unwrap();
            assert_eq!(client.end(ids[1], 40, read), Err(htc::INVALID_TASK_ID));
            assert_eq!(client.wait(ids[1]), None);

            computer.send(HTCS, &calls[0].notification());
            assert_eq!(client.wait_notification(ids[0]), Some(TaskState::Notified));
            client.notify(ids[0]).unwrap();
            let notification = computer.next_call(HTCS);
            assert_eq!(notification, calls[0].notification());
            // Too much data only fails this call.
            computer.send(HTCS, &calls[0].answer(&[], b"123456"));
            events[0].wait();
            let result = client.end(ids[0], 40, |response| response.body.map(drop));
            assert_eq!(result, Err(htc::INVALID_SIZE));
            fixture.close();
        });
    }
}

#[test]
fn large_bodies() {
    run(|| {
        let fixture = fixture!();
        let mut computer = fixture.connect();
        let data: Vec<u8> = (0..MAX_BODY_SIZE).map(|index| (index * 3) as u8).collect();
        for (body_size, max_response_size) in [(MAX_BODY_SIZE, 0), (0, MAX_BODY_SIZE)] {
            let request = Request {
                body_size,
                max_response_size,
                ..ECHO
            };
            let id = fixture
                .client
                .begin(&request, |_, body| {
                    body.copy_from_slice(&data[..body_size]);
                    Ok([0; 5])
                })
                .unwrap();
            let call = computer.answer(HTCS, &[], &data[..max_response_size]);
            assert!(call.body == data[..body_size]);
            fixture.client.wait(id);
            let result = fixture.client.end(id, 40, |response| {
                assert!(response.body? == &data[..max_response_size]);
                Ok(())
            });
            assert_eq!(result, Ok(()));
        }
        let request = Request {
            body_size: MAX_BODY_SIZE,
            max_response_size: 1,
            ..ECHO
        };
        assert_eq!(empty(fixture.client, &request), Err(htc::INVALID_SIZE));
        fixture.close();
    });
}

#[test]
fn limits() {
    run(|| {
        let fixture = fixture!();
        let client = fixture.client;
        // Without a connection, tasks fail but stay until somebody asks.
        let id = empty(client, &ECHO).unwrap();
        let error = htc::TASK_QUEUE_NOT_AVAILABLE;
        assert_eq!(client.wait(id), Some(TaskState::Cancelled(error)));
        assert_eq!(client.notify(id), Err(error));
        assert_eq!(end(client, id), Err(error));
        assert_eq!(end(client, id), Err(htc::INVALID_TASK_ID));

        let mut computer = fixture.connect();
        let request = Request {
            event: TaskEvent::Limited,
            ..ECHO
        };
        let limited: Vec<_> = (0..0x22)
            .map(|_| empty(client, &request).unwrap())
            .collect();
        assert_eq!(empty(client, &request), Err(htcs::INVALID_TASK));
        let others: Vec<_> = (0..MAX_TASKS - 0x22)
            .map(|_| empty(client, &ECHO).unwrap())
            .collect();
        assert_eq!(empty(client, &ECHO), Err(htc::OUT_OF_RPC_TASK));
        for id in limited.iter().chain(&others) {
            let call = computer.answer(HTCS, &[i64::from(*id) * 2], &[]);
            assert_eq!(call.task_id, *id);
        }
        for id in limited.iter().chain(&others) {
            client.wait(*id);
            assert_eq!(end(client, *id), Ok(i64::from(*id) * 2));
        }
        // The IDs come back in the order in which they were freed.
        let again = empty(client, &request).unwrap();
        assert_ne!(again, others[others.len() - 1]);
        assert_eq!(end(client, again), Err(htc::TASK_NOT_COMPLETED));
        for id in [0x48, u32::MAX] {
            assert_eq!(end(client, id), Err(htc::INVALID_TASK_ID));
        }
        fixture.close();
    });
}

#[test]
fn sockets_end_their_tasks() {
    run(|| {
        let fixture = fixture!();
        let client = fixture.client;
        let mut computer = fixture.connect();
        let socket = |socket| Request {
            sockets: Sockets::One(socket),
            ..ECHO
        };
        let plain = empty(client, &socket(5)).unwrap();
        let notifies = Request {
            notifies_cancellation: true,
            ..socket(5)
        };
        let notifies = empty(client, &notifies).unwrap();
        let outlives = Request {
            outlives_sockets: true,
            ..socket(5)
        };
        let outlives = empty(client, &outlives).unwrap();
        let other = empty(client, &socket(6)).unwrap();
        let list = Request {
            body_size: 12,
            sockets: Sockets::InBody,
            ..ECHO
        };
        let list = client
            .begin(&list, |_, body| {
                for (bytes, socket) in body.chunks_mut(4).zip([1, 5, 2i32]) {
                    bytes.copy_from_slice(&socket.to_ne_bytes());
                }
                Ok([0; 5])
            })
            .unwrap();
        let calls: Vec<_> = (0..5).map(|_| computer.next_call(HTCS)).collect();
        assert_eq!(client.belongs_to(plain, 40, 5), Ok(true));
        assert_eq!(client.belongs_to(outlives, 40, 5), Ok(true));
        assert_eq!(client.belongs_to(plain, 40, 6), Ok(false));
        assert_eq!(client.belongs_to(list, 40, 5), Ok(false));
        assert_eq!(client.belongs_to(plain, 41, 5), Err(htc::INVALID_TASK_ID));

        client.cancel_socket(5);
        let cancelled = Some(TaskState::Cancelled(htc::TASK_CANCELLED));
        for id in [plain, notifies, list] {
            assert_eq!(client.wait(id), cancelled);
            assert_eq!(end(client, id), Err(htc::TASK_CANCELLED));
        }
        for id in [outlives, other] {
            assert_eq!(client.state(id), Some(TaskState::Started));
        }
        let notification = computer.next_call(HTCS);
        assert_eq!(notification, calls[1].notification());

        // The computer still answers, which frees the task.
        for call in &calls {
            computer.send(HTCS, &call.answer(&[3], &[]));
        }
        assert_eq!(client.wait(other), Some(TaskState::Completed));
        for id in [plain, notifies, list] {
            while client.state(id).is_some() {
                settle();
            }
        }
        client.wait(outlives);
        assert_eq!((end(client, outlives), end(client, other)), (Ok(3), Ok(3)));
        fixture.close();
    });
}

#[test]
fn a_lost_connection_ends_all_tasks() {
    run(|| {
        let fixture = fixture!();
        let client = fixture.client;
        for round in 1..=3 {
            let mut computer = fixture.connect();
            let waiting = empty(client, &ECHO).unwrap();
            computer.answer(HTCS, &[1], &[]);
            client.wait(waiting);
            assert_eq!(end(client, waiting), Ok(1));

            let waiting = empty(client, &ECHO).unwrap();
            let completed = empty(client, &ECHO).unwrap();
            let call = computer.next_call(HTCS);
            computer.answer(HTCS, &[2], &[]);
            client.wait(completed);
            // Half of an answer does not count.
            computer.write(HTCS, &call.answer(&[], &[]).to_bytes()[..0x20]);
            let waiter = spawn(move || {
                assert_eq!(
                    client.wait(waiting),
                    Some(TaskState::Cancelled(htc::CANCELLED))
                );
            });
            settle();
            computer.disconnect();
            waiter.join();
            for id in [waiting, completed] {
                assert_eq!(end(client, id), Err(htc::CANCELLED));
            }
            assert_eq!(fixture.changes.lock().len(), 2 * round);
        }
        fixture.close();
    });
}

#[test]
fn clients_share_the_tasks() {
    run(|| {
        static TASKS: TaskTable = TaskTable::new();
        static MEMORY: RpcMemory = RpcMemory::new();
        static OTHER_MEMORY: RpcMemory = RpcMemory::new();
        let fixture = Fixture::new(manager!(), &TASKS, &MEMORY);
        let client = fixture.client;
        let other = &RpcClient::new(fixture.manager, HTCMISC_CLIENT, &TASKS, &OTHER_MEMORY);
        let theirs = empty(other, &ECHO).unwrap();

        let mut computer = fixture.connect();
        let ours = empty(client, &ECHO).unwrap();
        assert_ne!(ours, theirs);
        assert_eq!(end(client, theirs), Err(htc::INVALID_TASK_ID));

        let mut answer = computer.next_call(HTCS).answer(&[1], &[]);
        answer.task_id = theirs;
        computer.send(HTCS, &answer);
        assert_eq!(
            client.wait(ours),
            Some(TaskState::Cancelled(htc::CANCELLED))
        );
        assert_eq!(end(client, ours), Err(htc::CANCELLED));
        assert_eq!(end(other, theirs), Err(htc::TASK_QUEUE_NOT_AVAILABLE));
        computer.disconnect();
        fixture.close();
    });
}

#[test]
fn bad_packets_end_the_channel() {
    run(|| {
        let fixture = fixture!();
        let client = fixture.client;
        let changes: [fn(&mut Rpc); 5] = [
            |packet| packet.task_id += 1,
            |packet| packet.task_id = u32::MAX,
            |packet| packet.category = Rpc::REQUEST,
            |packet| packet.category = 77,
            |packet| packet.body = vec![0; 0xE400 - 0x40 + 1],
        ];
        for change in changes {
            let mut computer = fixture.connect();
            let id = empty(client, &ECHO).unwrap();
            let mut answer = computer.next_call(HTCS).answer(&[], &[]);
            change(&mut answer);
            computer.send(HTCS, &answer);
            assert_eq!(client.wait(id), Some(TaskState::Cancelled(htc::CANCELLED)));
            assert_eq!(end(client, id), Err(htc::CANCELLED));

            // Channels of services connect once for each connection to a computer.
            while fixture.changes.lock().last() != Some(&false) {
                settle();
            }
            settle();
            let state = fixture.manager.channel(HTCS).state();
            assert_eq!(state, ChannelState::Unconnectable);
            let id = empty(client, &ECHO).unwrap();
            assert_eq!(end(client, id), Err(htc::TASK_QUEUE_NOT_AVAILABLE));
            computer.disconnect();
        }
        fixture.close();
    });
}
