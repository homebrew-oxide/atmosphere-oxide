// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A program that uses the service, and a computer that a script plays.

use ams_htc::rpc::TaskTable;
use ams_htc::{Misc, MiscMemory, Observer, Part};
use ams_htc_server::*;
use ams_htcfs::{Client, ClientMemory};
use ams_htclow::{ChannelState, DriverType, Manager};
use ams_htclow_mock::*;
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_psc::PmState;
use ams_results::{fs, htc, sf};
use ams_sf::{Object, Session};
use ams_svc_user::simulation::run;
use ams_svc_user::{OwnedHandle, wait_synchronization};
use ams_tma::{HtcManagerClient, IHtcManager};

const GET_ENVIRONMENT_VARIABLE: u16 = 16;
const GET_ENVIRONMENT_VARIABLE_LENGTH: u16 = 17;
const RUN_ON_HOST: u16 = 19;
const SET_TARGET_NAME: u16 = 22;

/// For the working directory, over the channel for files.
const GET_WORKING_DIRECTORY: u16 = 58;
const GET_WORKING_DIRECTORY_SIZE: u16 = 59;

struct Fixture {
    manager: &'static Manager,
    host: &'static Host,
    misc: &'static Misc,
    files: &'static Client,
    observer: &'static Observer,
    server: &'static HtcServer,
    session: &'static Session,
    threads: Vec<JoinHandle>,
}

macro_rules! fixture {
    () => {{
        static TASKS: TaskTable = TaskTable::new();
        static MISC: MiscMemory = MiscMemory::new();
        static FILES: ClientMemory = ClientMemory::new();
        let manager = manager!();
        let observer = shared(Observer::new());
        let misc = shared(Misc::new(manager, &TASKS, &MISC, observer));
        Fixture::new(
            manager,
            misc,
            shared(Client::new(manager, &FILES)),
            observer,
        )
    }};
}

impl Fixture {
    fn new(
        manager: &'static Manager,
        misc: &'static Misc,
        files: &'static Client,
        observer: &'static Observer,
    ) -> Self {
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        misc.start();
        files.start();
        let server = shared(HtcServer::new());
        let threads = (0..2)
            .map(|_| {
                let storage = shared(ThreadStorage::<0x8000>::new());
                let options = ThreadOptions::new("server", 16);
                storage.spawn(&options, || server.run()).unwrap()
            })
            .collect();
        let object = shared(HtcManager::new(misc, files, observer));
        let object = Object::<dyn IHtcManager>::from_static(object);
        let session = Session::new(server.connect(object).unwrap()).unwrap();
        Self {
            manager,
            host,
            misc,
            files,
            observer,
            server,
            session: shared(session),
            threads,
        }
    }

    fn client(&self) -> HtcManagerClient<&'static Session> {
        HtcManagerClient::from(self.session)
    }

    fn connect(&self) -> Computer {
        let mut computer = Computer::connect(self.manager, self.host, &[HTCS]);
        for (kind, params) in [(0, [0, 1]), (1, [0, 0])] {
            let version = answer_file_request(&mut computer, kind, &params, b"");
            assert_eq!(version, 0);
        }
        settle();
        computer
    }

    fn close(self) {
        self.server.request_stop();
        for thread in self.threads {
            thread.join();
        }
        self.files.stop();
        self.misc.stop();
        self.manager.close_driver();
    }
}

/// Answers a request without a body and returns its version.
fn answer_file_request(computer: &mut Computer, kind: u16, params: &[i64], body: &[u8]) -> u8 {
    let mut packet = computer.read(HTCFS, 0x40);
    assert_eq!(packet[6..16], [&kind.to_le_bytes()[..], &[0; 8]].concat());
    packet[4] = 1;
    packet[8..16].copy_from_slice(&body.len().to_le_bytes());
    packet[16..].fill(0);
    for (index, param) in params.iter().enumerate() {
        packet[16 + 8 * index..][..8].copy_from_slice(&param.to_le_bytes());
    }
    packet.extend(body);
    computer.write(HTCFS, &packet);
    packet[2]
}

fn answer(computer: &mut Computer, kind: u16, request: &[u8], params: &[i64], body: &[u8]) {
    let call = computer.answer(HTCMISC_CLIENT, params, body);
    assert_eq!((call.protocol, call.version, call.kind), (4, 2, kind));
    assert_eq!(call.params, [0; 5]);
    assert!(call.body == request);
}

fn is_signaled(event: &OwnedHandle) -> bool {
    wait_synchronization(&[event.raw()], 0).is_ok()
}

#[test]
fn variables() {
    run(|| {
        let fixture = fixture!();
        let client = fixture.client();
        let mut out = [0; 8];
        let result = client.get_environment_variable(&mut out, b"early\0");
        assert_eq!(result, Err(htc::TASK_QUEUE_NOT_AVAILABLE));
        let mut computer = fixture.connect();
        let long = &*vec![b'n'; 0x800].leak();
        let program = spawn(move || {
            let mut out = [0; 8];
            for name in [&b"PATH"[..], b"PATH\0"] {
                assert_eq!(client.get_environment_variable(&mut out, name), Ok(8));
                assert_eq!(&out, b"C:/tool\0");
                assert_eq!(client.get_environment_variable_length(name), Ok(8));
            }
            // It does not fit with the zero.
            let result = client.get_environment_variable(&mut out[..7], b"PATH");
            assert_eq!(result, Err(htc::NOT_ENOUGH_BUFFER));
            for error in [htc::NOT_FOUND, htc::CONNECTION_FAILURE, htc::UNKNOWN] {
                let result = client.get_environment_variable(&mut out, b"none");
                assert_eq!(result, Err(error));
                let result = client.get_environment_variable_length(b"none");
                assert_eq!(result, Err(error));
            }
            for size in 0..3 {
                let result = client.get_environment_variable_length(b"size");
                assert_eq!(result, Err(htc::UNKNOWN), "{size}");
            }
            let mut large = vec![0; 0x8000];
            let result = client.get_environment_variable(&mut large, b"large");
            assert_eq!(result, Ok(0x8000));
            assert!(large[..0x7FFF].iter().all(|byte| *byte == 5) && large[0x7FFF] == 0);
            // More than that does not fit into an answer.
            let result = client.get_environment_variable(&mut large, b"large");
            assert_eq!(result, Err(htc::UNKNOWN));

            for name in [long, b"a\0b", b"a\0\0"] {
                let result = client.get_environment_variable(&mut out, name);
                assert_eq!(result, Err(htc::UNKNOWN));
                let result = client.get_environment_variable_length(name);
                assert_eq!(result, Err(htc::UNKNOWN));
            }
            let result = client.get_environment_variable_length(&long[1..]);
            assert_eq!(result, Ok(1));
        });
        let get = GET_ENVIRONMENT_VARIABLE;
        let get_length = GET_ENVIRONMENT_VARIABLE_LENGTH;
        for _ in 0..2 {
            answer(&mut computer, get, b"PATH", &[0], b"C:/tool");
            answer(
                &mut computer,
                get_length,
                b"PATH",
                &[0],
                &8i64.to_le_bytes(),
            );
        }
        answer(&mut computer, get, b"PATH", &[0], b"C:/tool");
        for result in [3, 2, 1] {
            answer(&mut computer, get, b"none", &[result], b"");
            answer(&mut computer, get_length, b"none", &[result], b"");
        }
        for size in [
            &(-1i64).to_le_bytes()[..],
            &(1i64 << 31).to_le_bytes(),
            b"four",
        ] {
            answer(&mut computer, get_length, b"size", &[0], size);
        }
        for size in [0x7FFF, 0x8000] {
            answer(&mut computer, get, b"large", &[0], &vec![5; size]);
        }
        answer(
            &mut computer,
            get_length,
            &long[1..],
            &[0],
            &1i64.to_le_bytes(),
        );
        program.join();

        let program = spawn(move || {
            let result = client.get_environment_variable_length(b"late");
            assert_eq!(result, Err(htc::CANCELLED));
        });
        computer.next_call(HTCMISC_CLIENT);
        computer.disconnect();
        program.join();
        fixture.close();
    });
}

#[test]
fn commands_on_the_computer() {
    run(|| {
        let fixture = fixture!();
        let client = fixture.client();
        let (early, end) = client.run_on_host_start(b"early").unwrap();
        assert!(is_signaled(&end.unwrap()));
        assert_eq!(
            client.run_on_host_results(early),
            Err(htc::TASK_QUEUE_NOT_AVAILABLE)
        );
        let mut computer = fixture.connect();
        let long = client.run_on_host_start(&[b'x'; 0x2000]);
        assert_eq!(long.unwrap_err(), htc::NOT_ENOUGH_BUFFER);

        let (first, first_end) = client.run_on_host_start(b"make all").unwrap();
        let (second, second_end) = client.run_on_host_start(&[b'x'; 0x1FFF]).unwrap();
        let ends = [first_end.unwrap(), second_end.unwrap()];
        let [make, other] = [(); 2].map(|()| computer.next_call(HTCMISC_CLIENT));
        assert_eq!((make.kind, &make.body[..]), (RUN_ON_HOST, &b"make all"[..]));
        assert_eq!((other.kind, other.body.len()), (RUN_ON_HOST, 0x1FFF));
        settle();
        assert!(!is_signaled(&ends[0]) && !is_signaled(&ends[1]));

        computer.send(HTCMISC_CLIENT, &other.answer(&[-3], &[]));
        settle();
        assert!(!is_signaled(&ends[0]) && is_signaled(&ends[1]));
        assert_eq!(client.run_on_host_results(second), Ok(-3));
        // The ID is not valid anymore.
        assert_eq!(
            client.run_on_host_results(second),
            Err(htc::INVALID_TASK_ID)
        );
        assert_eq!(client.run_on_host_results(1000), Err(htc::INVALID_TASK_ID));
        computer.disconnect();
        settle();
        assert!(is_signaled(&ends[0]));
        assert_eq!(client.run_on_host_results(first), Err(htc::CANCELLED));
        fixture.close();
    });
}

#[test]
fn state_of_the_connection() {
    run(|| {
        let fixture = fixture!();
        let client = fixture.client();
        let connect = client.get_host_connection_event().unwrap().unwrap();
        let disconnect = client.get_host_disconnection_event().unwrap().unwrap();
        let state = || {
            settle();
            assert_ne!(is_signaled(&connect), is_signaled(&disconnect));
            is_signaled(&connect)
        };
        // The service for sockets is not here.
        fixture.observer.set_connected(Part::Sockets, true);
        assert!(!state());
        let mut computer = fixture.connect();
        assert!(state());

        // Nobody can change the name, but the request is fine.
        let request = Rpc {
            protocol: 4,
            version: 2,
            category: Rpc::REQUEST,
            kind: SET_TARGET_NAME,
            task_id: 0,
            params: [0; 5],
            body: vec![b'n'; 0x400 - 0x40],
        };
        for _ in 0..5 {
            computer.send(HTCMISC_SERVER, &request);
        }
        assert!(state());
        let bad = [
            Rpc {
                body: vec![0; 0x400 - 0x40 + 1],
                ..request.clone()
            },
            request.notification(),
        ];
        for bad in bad {
            computer.send(HTCMISC_SERVER, &bad);
            assert!(!state());
            let state_of = |key| fixture.manager.channel(key).state();
            assert_eq!(state_of(HTCMISC_SERVER), ChannelState::Unconnectable);
            assert_eq!(state_of(HTCMISC_CLIENT), ChannelState::Connected);
            computer.disconnect();
            settle();
            computer = fixture.connect();
            assert!(state());
        }
        computer.disconnect();
        assert!(!state());
        fixture.close();
    });
}

#[test]
fn the_working_directory() {
    run(|| {
        let fixture = fixture!();
        let client = fixture.client();
        let result = client.get_working_directory_path_size();
        assert_eq!(result, Err(fs::TARGET_NOT_FOUND));
        let mut computer = fixture.connect();
        let program = spawn(move || {
            assert_eq!(client.get_working_directory_path_size(), Ok(5));
            let mut out = [1; 0x100];
            assert_eq!(client.get_working_directory_path(&mut out, 5), Ok(()));
            assert_eq!(&out[..5], b"C:/w\0");
            // The length can be wrong, but nothing goes behind the buffer.
            for (size, max_len) in [(0x100, 4), (0x100, -1), (0x100, 0), (4, 0x100)] {
                let result = client.get_working_directory_path(&mut out[..size], max_len);
                assert_eq!(result, Err(fs::TARGET_NOT_FOUND));
            }
        });
        let size = GET_WORKING_DIRECTORY_SIZE;
        assert_eq!(answer_file_request(&mut computer, size, &[0, 5], b""), 1);
        for _ in 0..5 {
            answer_file_request(&mut computer, GET_WORKING_DIRECTORY, &[0], b"C:/w");
        }
        program.join();
        fixture.close();
    });
}

#[test]
fn commands_for_other_hardware() {
    run(|| {
        let fixture = fixture!();
        let client = fixture.client();
        let error = Err(sf::NOT_SUPPORTED);
        let out = &mut [0; 0x10];
        assert_eq!(
            client.get_host_connection_event_for_system().map(drop),
            error
        );
        assert_eq!(
            client.get_host_disconnection_event_for_system().map(drop),
            error
        );
        assert_eq!(client.get_bridge_ip_address(out), error);
        assert_eq!(client.get_bridge_port(out), error);
        assert_eq!(client.set_cradle_attached(true), error);
        assert_eq!(client.get_bridge_subnet_mask(out), error);
        assert_eq!(client.get_bridge_mac_address(out), error);
        assert_eq!(client.set_bridge_ip_address(b"1"), error);
        assert_eq!(client.set_bridge_subnet_mask(b"1"), error);
        assert_eq!(client.set_bridge_port(b"1"), error);
        fixture.close();
    });
}

#[test]
fn sleep_and_wake_up() {
    run(|| {
        let fixture = fixture!();
        let mut computer = fixture.connect();
        let host = fixture.host;
        host.take_log();
        let states = shared(ams_os::Mutex::new(PowerStates::new(fixture.manager)));
        let change = |state| spawn(move || states.lock().change(state));

        for state in [PmState::FULL_AWAKE, PmState::SHUTDOWN_READY] {
            change(state).join();
            assert_eq!(host.take_log(), [""; 0]);
        }
        change(PmState::MINIMUM_AWAKE).join();
        assert!(host.expect_control(INFORMATION).contains("Asleep"));
        let program = change(PmState::SLEEP_READY);
        host.expect_control(SUSPEND + ANSWER);
        host.control(SUSPEND, &[]);
        program.join();
        assert_eq!(host.take_log().last(), Some(&"suspend"));
        for state in [
            PmState::ESSENTIAL_SERVICES_SLEEP_READY,
            PmState::ESSENTIAL_SERVICES_AWAKE,
        ] {
            change(state).join();
            assert_eq!(host.take_log(), [""; 0]);
        }
        change(PmState::MINIMUM_AWAKE).join();
        assert_eq!(host.take_log(), ["resume"]);
        host.plug(true);
        host.expect_control(RESUME + ANSWER);
        host.control(RESUME, &[]);
        change(PmState::FULL_AWAKE).join();
        assert!(host.expect_control(INFORMATION).contains("Awake"));
        // The connection is still there.
        let client = fixture.client();
        let program = spawn(move || {
            assert_eq!(client.get_environment_variable_length(b"a"), Ok(1));
        });
        let kind = GET_ENVIRONMENT_VARIABLE_LENGTH;
        answer(&mut computer, kind, b"a", &[0], &1i64.to_le_bytes());
        program.join();
        fixture.close();
    });
}
