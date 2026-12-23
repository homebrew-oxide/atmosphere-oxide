// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Servers that wait for requests and other objects at once.

mod common;

use ams_os::{ClearMode, Event, MultiWaitHolder, ReceiveError, TimerEvent, reply_and_receive};
use ams_results::{Result, os, svc};
use ams_svc_user::ipc::{MessageBuffer, MessageCounts, MessageHeader};
use ams_svc_user::simulation::run;
use ams_svc_user::{Handle, create_session, send_sync_request, with_thread_local_region};
use common::{ms, shared, spawn};

/// Writes a message without data.
fn write(tag: u16) {
    let header = MessageHeader::new(tag, false, MessageCounts::default());
    with_thread_local_region(|region| {
        MessageBuffer::new(&region.message_buffer).set_header(header)
    });
}

fn tag() -> u16 {
    with_thread_local_region(|region| MessageBuffer::new(&region.message_buffer).header().tag())
}

fn send(session: Handle, request: u16) -> Result<u16> {
    write(request);
    // SAFETY: The message has no data.
    unsafe { send_sync_request(session) }?;
    Ok(tag())
}

fn receive(
    holders: &mut [MultiWaitHolder<'_>],
    reply: Option<(Handle, u16)>,
) -> Result<usize, ReceiveError> {
    write(reply.map_or(0, |(_, tag)| tag));
    // SAFETY: The messages have no data.
    unsafe { reply_and_receive(holders, reply.map(|(session, _)| session)) }
}

#[test]
fn a_server_also_waits_for_events_and_timers() {
    run(|| {
        let event = shared(Event::new(false, ClearMode::Auto));
        let timer = TimerEvent::new(ClearMode::Auto);
        let (server, client) = create_session(false, 0).unwrap();
        let session = client.raw();
        let mut holders = [
            MultiWaitHolder::from(event),
            MultiWaitHolder::from(&timer),
            MultiWaitHolder::for_handle(server.raw()),
        ];
        timer.start_one_shot(ms(5));
        let thread = spawn("client", 20, move || {
            assert_eq!(send(session, 4), Ok(14));
            assert_eq!(send(session, 5), Ok(15));
            event.signal();
            assert_eq!(send(session, 6), Err(svc::SESSION_CLOSED));
        });

        assert_eq!(receive(&mut holders, None), Ok(2));
        assert_eq!(tag(), 4);
        assert_eq!(receive(&mut holders, Some((server.raw(), 14))), Ok(2));
        assert_eq!(tag(), 5);

        // The client signals the event after the reply.
        assert_eq!(receive(&mut holders, Some((server.raw(), 15))), Ok(0));
        assert!(event.try_wait());
        assert_eq!(receive(&mut holders[..2], None), Ok(1));
        drop(server);
        thread.join();
    });
}

#[test]
fn a_reply_is_sent_even_if_an_object_is_signaled_already() {
    run(|| {
        let event = Event::new(false, ClearMode::Auto);
        event.signal();
        let (server, client) = create_session(false, 0).unwrap();
        let session = client.raw();
        let thread = spawn("client", 20, move || assert_eq!(send(session, 4), Ok(14)));
        let mut session_only = [MultiWaitHolder::for_handle(server.raw())];
        assert_eq!(receive(&mut session_only, None), Ok(0));

        let mut holders = [
            MultiWaitHolder::for_handle(server.raw()),
            MultiWaitHolder::from(&event),
        ];
        assert_eq!(receive(&mut holders, Some((server.raw(), 14))), Ok(1));
        thread.join();
    });
}

#[test]
fn errors_name_the_session() {
    run(|| {
        let event = Event::new(false, ClearMode::Auto);
        let (server, client) = create_session(false, 0).unwrap();
        let mut holders = [
            MultiWaitHolder::from(&event),
            MultiWaitHolder::for_handle(server.raw()),
        ];
        drop(client);
        let closed = ReceiveError {
            error: os::SESSION_CLOSED_FOR_RECEIVE,
            index: Some(1),
        };
        assert_eq!(receive(&mut holders, None), Err(closed));
    });
}
