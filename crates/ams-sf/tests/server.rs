// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How the server for CMIF handles its sessions, threads and memory.

mod common;

use std::sync::atomic::{AtomicU32, Ordering};

use ams_os::thread::JoinHandle;
use ams_os::{ClearMode, KernelEvent};
use ams_results::{fs, sf, svc};
use ams_sf::*;
use ams_svc_user::{connect_to_port, create_port, simulation};

use common::*;

#[test]
fn answers_deferred_requests_later() {
    simulation::run(|| {
        let server: &'static Server = shared(Server::new());
        let thread = spawn("server", || {
            let mut waiting = Vec::new();
            while let Some(signaled) = server.wait_signaled() {
                waiting.extend(server.process(signaled).unwrap());
                waiting = waiting
                    .into_iter()
                    .filter_map(|request| server.resume(request))
                    .collect();
            }
            assert_eq!(waiting.len(), 1);
            waiting
                .into_iter()
                .for_each(|request| server.abandon(request));
        });
        let connect = || Session::new(server.connect(example()).unwrap()).unwrap();
        let session = connect();
        let client = spawn("client", move || {
            assert_eq!(ExampleClient::from(&session).defer(5), Ok(5));
            // The session goes on as usual after that.
            assert_eq!(
                ExampleClient::from(&session).fail(),
                Err(fs::SD_CARD_NOT_PRESENT)
            );
        });
        let session = connect();
        let abandoned = spawn("abandoned", move || {
            let result = ExampleClient::from(&session).defer(1000);
            assert_eq!(result, Err(svc::SESSION_CLOSED));
        });
        ams_svc_user::sleep_thread(1);
        // Every request of another client is a new chance.
        let other = connect();
        for _ in 0..5 {
            assert_eq!(ExampleClient::from(&other).context(), Ok(0));
        }
        client.join();
        drop(other);
        server.request_stop();
        abandoned.join();
        thread.join();
    });
}

fn use_everything(client: &ExampleClient<Session>, number: u32) {
    let counter = client.counter(number).unwrap().1.unwrap();
    for round in 1..=10 {
        let input = [round as u8 ^ number as u8; 0x40];
        let mut output = [0; 0x40];
        assert_eq!(client.reverse_auto(&input, 0, &mut output), Ok(0x40));
        assert_eq!(output, input);
        assert_eq!(counter.add(1), Ok(number + round));
    }
}

#[test]
fn several_threads_serve_several_clients() {
    static OBJECTS_MADE: AtomicU32 = AtomicU32::new(0);

    for seed in 0..20 {
        simulation::run_shuffled(seed, || {
            OBJECTS_MADE.store(0, Ordering::Relaxed);
            let fixture = Fixture::new(3);
            let (port, shared_port) = create_port(4, false, None).unwrap();
            fixture.server.register_object(port, example());
            let (port, own_port) = create_port(4, false, None).unwrap();
            fixture.server.register_factory(port, || {
                OBJECTS_MADE.fetch_add(1, Ordering::Relaxed);
                Ok(example().into())
            });
            let before = simulation::open_handles();
            let clients = (0..4).map(|number| {
                let port = [&shared_port, &own_port][number as usize % 2];
                let session = connect_to_port(port.raw()).unwrap();
                spawn("client", move || {
                    let session = Session::new(session).unwrap();
                    use_everything(&session.into(), number * 100);
                })
            });
            let clients: Vec<_> = clients.collect();
            clients.into_iter().for_each(JoinHandle::join);
            ams_svc_user::sleep_thread(1);
            assert_eq!(COUNTERS.len(), 0);
            // Every example keeps an event, and never goes away here.
            assert_eq!(OBJECTS_MADE.load(Ordering::Relaxed), 2);
            assert_eq!(simulation::open_handles(), before + 2);
            fixture.stop();
        });
    }
}

#[test]
fn waits_for_an_event_of_the_program_too() {
    static SIGNALS: AtomicU32 = AtomicU32::new(0);

    simulation::run(|| {
        let server: &'static Server = shared(Server::new());
        let event: &'static KernelEvent = shared(KernelEvent::create(ClearMode::Manual).unwrap());
        let thread = spawn("server", move || {
            while let Some(wakeup) = server.wait_signaled_or(event) {
                match wakeup {
                    Wakeup::Event => {
                        event.clear();
                        SIGNALS.fetch_add(1, Ordering::Relaxed);
                    }
                    Wakeup::Server(signaled) => {
                        assert!(server.process(signaled).unwrap().is_none())
                    }
                }
            }
        });
        let client = ExampleClient::from(Session::new(server.connect(example()).unwrap()).unwrap());
        for round in 0..5 {
            assert_eq!(SIGNALS.load(Ordering::Relaxed), round);
            assert_eq!(client.context(), Ok(0));
            event.signal();
            // The server sees the event before the request.
            assert_eq!(client.context(), Ok(0));
        }
        event.signal();
        ams_svc_user::sleep_thread(1);
        assert_eq!(SIGNALS.load(Ordering::Relaxed), 6);
        drop(client);
        server.request_stop();
        thread.join();
    });
}

#[test]
fn stops_and_goes_on() {
    simulation::run(|| {
        let fixture = Fixture::new(2);
        let server = fixture.server;
        let session = fixture.connect(example());
        assert_eq!(ExampleClient::from(&session).context(), Ok(0));
        fixture.stop();
        server.cancel_stop();
        let thread = spawn("server", || server.run());
        assert_eq!(ExampleClient::from(&session).context(), Ok(0));
        drop(session);
        server.request_stop();
        thread.join();
    });
}

/// Nothing gets lost when the server is full, and the places are free again later.
#[test]
fn has_a_fixed_number_of_places() {
    simulation::run(|| {
        // Eight sessions, two domains and six objects in them.
        let fixture = Fixture::new(1);
        let example = example();
        let connect = || fixture.server.connect(example.clone());
        let handles = simulation::open_handles();
        let mut sessions: Vec<_> = (0..8)
            .map(|_| Session::new(connect().unwrap()).unwrap())
            .collect();
        let full = sf::hipc::OUT_OF_SESSION_MEMORY;
        assert_eq!(connect().map(drop), Err(full));
        assert_eq!(sessions[0].try_clone().map(drop), Err(full));
        // There is no session for the new object, so the client loses its own.
        let client = ExampleClient::from(sessions.pop().unwrap());
        assert_eq!(client.counter(1).map(drop), Err(svc::SESSION_CLOSED));
        assert_eq!(COUNTERS.len(), 0);
        drop(client);

        let mut domains: Vec<_> = (0..2)
            .map(|_| sessions.pop().unwrap().into_domain().unwrap())
            .collect();
        let result = sessions.pop().unwrap().into_domain();
        assert_eq!(result.map(drop), Err(sf::hipc::OUT_OF_DOMAINS));

        let client = ExampleClient::from(domains[0].root());
        let counters: Vec<_> = (0..4)
            .map(|number| client.counter(number).unwrap().1.unwrap())
            .collect();
        let other = ExampleClient::from(domains[1].root());
        assert_eq!(other.counter(4).map(drop), Err(svc::SESSION_CLOSED));
        assert_eq!(COUNTERS.len(), 4);
        for (number, counter) in counters.iter().enumerate() {
            assert_eq!(counter.add(1), Ok(number as u32 + 1));
        }
        drop((counters, client, other));
        domains.clear();
        ams_svc_user::sleep_thread(1);
        assert_eq!(COUNTERS.len(), 0);
        let session = Session::new(connect().unwrap()).unwrap();
        let domain = session.into_domain().unwrap();
        let client = ExampleClient::from(domain.root());
        assert!(client.counter(0).unwrap().1.is_some());

        drop(client);
        drop((domain, sessions));
        ams_svc_user::sleep_thread(1);
        assert_eq!(simulation::open_handles(), handles);
        fixture.stop();
    });
}

#[test]
#[should_panic = "PORTS + SESSIONS must be at most 64"]
fn has_no_more_places_than_a_thread_can_wait_for() {
    let _ = ServerManager::<1, 64>::new();
}
