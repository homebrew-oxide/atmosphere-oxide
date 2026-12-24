// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The connection with a computer that a script plays.

use ams_htclow::*;
use ams_htclow_mock::*;
use ams_os::{ClearMode, Event};
use ams_results::htclow::*;
use ams_svc_user::simulation::{run, run_shuffled};

const SERVICES: [ChannelKey; 4] = [HTCFS, HTCMISC_CLIENT, HTCMISC_SERVER, HTCS];

/// Connects everything and reads the first packets of the service channels.
fn connect_all(manager: &'static Manager, host: &Host) {
    host.start();
    let threads = connect_services(manager, &SERVICES);
    host.ready();
    for thread in threads {
        thread.join();
    }
    for _ in SERVICES {
        assert_eq!(host.next().kind, MAX_DATA);
    }
}

#[test]
fn handshake() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        assert_eq!(manager.open_driver(host, &device()), Err(DRIVER_OPENED));
        assert_eq!(manager.driver_type(), DriverType::Usb);

        // The computer can ask who is there at any time.
        host.plug(true);
        host.control(BEACON_QUERY, &[]);
        let beacon = host.expect_control(BEACON_QUERY + ANSWER);
        assert_eq!(
            beacon,
            "{\r\n  \"Spec\" : \"NX\",\r\n  \"Conn\" : \"USB-gen2\",\r\n  \"HW\" : \"EDEV\",\r\n  \
             \"Name\" : \"my console\",\r\n  \"SN\" : \"XAW1\",\r\n  \"FW\" : \"18.0.0\",\r\n  \
             \"Prot\" : \"5\"\r\n}\r\n"
        );

        let channel = manager
            .open(HTCS, ChannelConfig::DEFAULT, buffers(0x100, 0x100))
            .unwrap();
        assert_eq!(channel.state(), ChannelState::Unconnectable);
        assert_eq!(channel.connect(), Err(INVALID_CHANNEL_STATE));
        channel.close().unwrap();

        host.control(CONNECT, &[]);
        assert_eq!(host.expect_control(CONNECT + ANSWER), beacon);
        host.control(READY, READY_BODY.as_bytes());
        // The answer waits for the last service channel.
        let mut threads = connect_services(manager, &SERVICES[..3]);
        assert_eq!(host.try_next(), None);
        threads.extend(connect_services(manager, &SERVICES[3..]));
        let list = host.expect_control(READY + ANSWER);
        assert!(list.contains("\"3:0:2\"") && list.contains("\"Prot\" : 5"));
        for thread in threads {
            thread.join();
        }
        // Each channel tells how much fits.
        let mut keys = SERVICES.map(|_| {
            let packet = host.next();
            assert_eq!((packet.kind, packet.share), (MAX_DATA, 0x1000));
            packet.channel
        });
        keys.sort();
        assert_eq!(keys, SERVICES);

        // The numbers of control packets go up.
        host.control(BEACON_QUERY, &[]);
        let first = host.next().offset;
        host.control(BEACON_QUERY, &[]);
        assert_eq!(host.next().offset, first.wrapping_add(1));

        manager.notify_power_state(false);
        assert_eq!(
            host.expect_control(INFORMATION),
            "{\r\n  \"Status\" : \"Asleep\"\r\n}\r\n"
        );

        manager.close_driver();
        assert_eq!(manager.driver_type(), DriverType::Unknown);
        assert_eq!(host.take_log(), ["open", "connect", "shut_down", "close"]);
        assert_eq!(manager.channel(HTCS).state(), ChannelState::Disconnected);
    });
}

#[test]
fn any_order_of_threads() {
    for seed in 0..40 {
        run_shuffled(seed, || {
            let manager = manager!();
            let host = Host::new(DriverType::Usb);
            manager.open_driver(host, &device()).unwrap();
            for _ in 0..2 {
                connect_all(manager, host);
                let channel = manager.channel(HTCS);
                host.max_data(HTCS, 8);
                host.data(HTCS, 0, 8, b"ping");
                let mut received = [0; 4];
                channel.receive(&mut received, ReceiveOption::All).unwrap();
                assert_eq!(&received, b"ping");
                channel.send(b"pong").unwrap();
                channel.flush().unwrap();
                loop {
                    let packet = host.next();
                    if packet.kind == DATA {
                        assert_eq!(packet.body, b"pong");
                        break;
                    }
                }
                host.plug(false);
                settle();
                for key in SERVICES {
                    let channel = manager.channel(key);
                    assert_eq!(channel.state(), ChannelState::Disconnected);
                    channel.close().unwrap();
                }
            }
            manager.close_driver();
        });
    }
}

#[test]
fn unsupported_channels_do_not_connect() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        host.start();
        let threads = connect_services(manager, &SERVICES[..3]);
        let channel = manager
            .open(HTCS, ChannelConfig::DEFAULT, buffers(8, 8))
            .unwrap();
        let last = spawn(move || {
            assert_eq!(channel.connect(), Err(INVALID_CHANNEL_STATE_DISCONNECTED));
        });
        host.control(
            READY,
            br#"{"Chan": ["1:0:0", "3:0:1", "3:0:2"], "Prot": 5}"#,
        );
        host.expect_control(READY + ANSWER);
        last.join();
        for thread in threads {
            thread.join();
        }
        assert_eq!(channel.state(), ChannelState::Disconnected);
        manager.close_driver();
    });
}

#[test]
fn data_in_both_directions_with_flow_control() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        connect_all(manager, host);
        let channel = manager.channel(HTCS);

        // Without room at the computer nothing goes out.
        channel.send(&[1; 100]).unwrap();
        assert_eq!(host.try_next(), None);
        host.max_data(HTCS, 30);
        let packet = host.expect_packet(DATA, HTCS);
        assert_eq!(
            (packet.offset, packet.body.len(), packet.share),
            (0, 30, 0x1000)
        );
        assert_eq!(host.try_next(), None);
        // The room can also come with data.
        host.data(HTCS, 0, 101, b"abc");
        let packet = host.expect_packet(DATA, HTCS);
        assert_eq!((packet.offset, packet.body.len()), (30, 70));
        assert_eq!(host.try_next(), None);

        let mut out = [0; 16];
        assert_eq!(channel.receive(&mut out, ReceiveOption::Any), Ok(3));
        assert_eq!(&out[..3], b"abc");
        // Reading makes room for more.
        assert_eq!(host.expect_packet(MAX_DATA, HTCS).share, 0x1003);
        assert_eq!(
            channel.receive(&mut out, ReceiveOption::NonBlocking),
            Err(NON_BLOCKING_RECEIVE_FAILED)
        );

        // More than the buffer needs a computer that reads.
        let writer = spawn(move || {
            let data: Vec<u8> = (0..0x5000u32).map(|index| index as u8).collect();
            assert_eq!(channel.send(&data), Ok(0x5000));
            channel.flush().unwrap();
        });
        let mut position = 100;
        while position < 0x5000 + 100 {
            host.max_data(HTCS, position + 0x700);
            while let Some(packet) = host.try_next() {
                assert_eq!(packet.offset as u64, position);
                for byte in packet.body {
                    assert_eq!(byte, (position - 100) as u8);
                    position += 1;
                }
            }
        }
        writer.join();

        // A receive for everything waits for the last byte.
        let reader = spawn(move || {
            let mut out = [0; 6];
            assert_eq!(channel.receive(&mut out, ReceiveOption::All), Ok(6));
            assert_eq!(&out, b"defghi");
        });
        host.data(HTCS, 3, 0x10000, b"def");
        settle();
        assert!(!reader.try_wait());
        host.data(HTCS, 6, 0x10000, b"ghi");
        reader.join();
        manager.close_driver();
    });
}

#[test]
fn packets_have_a_size_limit() {
    run(|| {
        for (driver_type, config, limit) in [
            (DriverType::Usb, ChannelConfig::DEFAULT, 0xE020),
            (DriverType::Usb, ChannelConfig::BULK, 0x3E000),
            (DriverType::Socket, ChannelConfig::DEFAULT, 0xE020),
            (DriverType::Socket, ChannelConfig::BULK, 0xE020),
        ] {
            let manager = manager!();
            let host = Host::new(driver_type);
            manager.open_driver(host, &device()).unwrap();
            connect_all(manager, host);
            let key = ChannelKey::new(ModuleId::HTCS, 0x90);
            host.max_data(key, u64::MAX);
            assert_eq!(host.expect_packet(ERROR, key).share, 0);

            let data: Vec<u8> = (0..0x5_0000u32).map(|index| (index >> 8) as u8).collect();
            let reader = spawn(move || {
                let mut received = Vec::new();
                host.max_data(key, u64::MAX);
                while received.len() < 0x5_0000 {
                    let packet = host.next();
                    if packet.kind == DATA {
                        assert_eq!(packet.offset as usize, received.len());
                        assert!(packet.body.len() <= limit);
                        assert!(packet.body.len() == limit || packet.body.len() < 0x2_0000);
                        received.extend(packet.body);
                    }
                }
                assert!(
                    (0..0x5_0000u32)
                        .map(|index| (index >> 8) as u8)
                        .eq(received)
                );
            });
            manager
                .with_data(key, config, &data, |channel| {
                    channel.connect()?;
                    channel.flush()
                })
                .unwrap();
            reader.join();
            for key in SERVICES {
                manager.channel(key).close();
            }
            manager.close_driver();
            // The manager can be used again.
            assert_eq!(host.take_log().last(), Some(&"close"));
        }
    });
}

#[test]
fn bulk_receive_goes_to_the_buffer_of_the_caller() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        connect_all(manager, host);
        let key = ChannelKey::new(ModuleId::HTCS, 0x48);

        let mut buffer = [0; 10];
        manager
            .with_receive_buffer(key, ChannelConfig::BULK, &mut buffer, |channel| {
                channel.connect()?;
                host.data(key, 0, 0, b"hello");
                host.data(key, 5, 0, b"world");
                channel.wait_receive(10, None)
            })
            .unwrap();
        assert_eq!(&buffer, b"helloworld");
        assert_eq!(manager.channel(key).state(), ChannelState::Disconnected);
        // There was no handshake for this one.
        assert_eq!(host.try_next(), None);

        // Too much data does not leave the buffer.
        let mut buffer = [0xFF; 10];
        let result =
            manager.with_receive_buffer(key, ChannelConfig::BULK, &mut buffer[..5], |channel| {
                channel.connect()?;
                host.data(key, 0, 0, b"abc");
                host.data(key, 3, 0, b"def");
                channel.wait_receive(5, None)
            });
        assert_eq!(result, Err(INVALID_CHANNEL_STATE_DISCONNECTED));
        assert_eq!(&buffer, b"abc\xFF\xFF\xFF\xFF\xFF\xFF\xFF");
        host.expect_packet(ERROR, key);

        // A wait can end early.
        let result =
            manager.with_receive_buffer(key, ChannelConfig::BULK, &mut buffer, |channel| {
                channel.connect()?;
                let cancel = Event::new(true, ClearMode::Manual);
                channel.wait_receive(5, Some(&cancel))
            });
        assert_eq!(result, Err(CHANNEL_WAIT_CANCELLED));
        manager.close_driver();
    });
}

#[test]
fn bulk_data_waits_for_a_small_buffer() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        connect_all(manager, host);
        let key = ChannelKey::new(ModuleId::HTCS, 0x48);
        let data: Vec<u8> = (0..1000u32).map(|index| (index * 7) as u8).collect();

        for _ in 0..2 {
            let channel = manager
                .open(key, ChannelConfig::BULK, buffers(0x10, 0))
                .unwrap();
            channel.connect().unwrap();
            host.data(key, 0, 0, &data[..600]);
            host.data(key, 600, 0, &data[600..]);
            let mut received = vec![0; data.len()];
            for chunk in received.chunks_mut(7) {
                channel.receive(chunk, ReceiveOption::All).unwrap();
            }
            assert_eq!(received, data);
            channel.close().unwrap();
        }

        // The other channels go on when somebody gives up.
        let end: [fn(Channel<'static>); 2] = [
            |channel| channel.shut_down(),
            |channel| assert!(channel.close().is_some()),
        ];
        for end in end {
            let channel = manager
                .open(key, ChannelConfig::BULK, buffers(0x10, 0))
                .unwrap();
            channel.connect().unwrap();
            host.data(key, 0, 0, &data);
            host.control(BEACON_QUERY, &[]);
            assert_eq!(host.try_next(), None);
            end(channel);
            // The computer learns that a channel is closed, but not that it was shut down.
            let kinds = [Some(host.next()), host.try_next()].map(|it| it.map(|it| it.kind));
            assert!(kinds.contains(&Some(BEACON_QUERY + ANSWER)));
            assert_eq!(kinds.contains(&Some(ERROR)), channel.close().is_none());
        }

        // So does the end of the connection.
        let channel = manager
            .open(key, ChannelConfig::BULK, buffers(0x10, 0))
            .unwrap();
        channel.connect().unwrap();
        host.data(key, 0, 0, &data);
        settle();
        manager.close_driver();
        assert_eq!(channel.state(), ChannelState::Disconnected);
    });
}

#[test]
fn disconnect_during_a_transfer() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        connect_all(manager, host);

        let sender = spawn(move || {
            // The buffer takes a part of it.
            let sent = manager.channel(HTCS).send(&[0; 0x3000]).unwrap();
            assert_eq!(sent, 0x1000);
            assert_eq!(
                manager.channel(HTCS).send(&[0; 1]),
                Err(INVALID_CHANNEL_STATE_DISCONNECTED)
            );
        });
        let receiver = spawn(move || {
            let mut out = [0; 8];
            assert_eq!(
                manager.channel(HTCFS).receive(&mut out, ReceiveOption::All),
                Err(CHANNEL_RECEIVE_BUFFER_EMPTY)
            );
            assert_eq!(&out[..3], b"abc");
        });
        let bulk = spawn(move || {
            let key = ChannelKey::new(ModuleId::HTCS, 0x90);
            let result = manager.with_data(key, ChannelConfig::BULK, &[7; 0x10_0000], |channel| {
                channel.connect()?;
                channel.flush()
            });
            assert_eq!(result, Err(INVALID_CHANNEL_STATE_DISCONNECTED));
        });
        host.set_capacity(0x4_0000);
        host.data(HTCFS, 0, 0, b"abc");
        settle();
        host.plug(false);
        sender.join();
        receiver.join();
        bulk.join();

        // What was not sent does not go to the next computer.
        assert_eq!(
            manager.channel(HTCS).receive(&mut [0], ReceiveOption::Any),
            Err(CHANNEL_RECEIVE_BUFFER_EMPTY)
        );
        host.plug(true);
        host.control(CONNECT, &[]);
        host.expect_control(CONNECT + ANSWER);
        host.max_data(HTCMISC_CLIENT, 0x100);
        assert_eq!(host.try_next(), None);
        manager.close_driver();
    });
}

#[test]
fn the_console_disconnects() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        // There is nothing to do without a connection.
        manager.disconnect();
        connect_all(manager, host);
        manager.disconnect();
        assert_eq!(host.expect_control(DISCONNECT + ANSWER), "");
        assert_eq!(manager.channel(HTCS).state(), ChannelState::Disconnected);
        // The computer can connect again over the same cable.
        for key in SERVICES {
            manager.channel(key).close().unwrap();
        }
        host.control(CONNECT, &[]);
        host.expect_control(CONNECT + ANSWER);
        let threads = connect_services(manager, &SERVICES);
        host.ready();
        for thread in threads {
            thread.join();
        }
        manager.close_driver();
    });
}

#[test]
fn a_lost_handshake_ends_the_wait() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        host.start();
        let channel = manager
            .open(HTCS, ChannelConfig::DEFAULT, buffers(8, 8))
            .unwrap();
        let event = channel.state_event().unwrap();
        event.clear();
        let waiting = spawn(move || {
            assert_eq!(channel.connect(), Err(INVALID_CHANNEL_STATE_DISCONNECTED));
        });
        settle();
        host.plug(false);
        waiting.join();
        event.wait();
        assert_eq!(channel.state(), ChannelState::Unconnectable);

        // The channel works with the next connection.
        host.start();
        settle();
        assert_eq!(channel.state(), ChannelState::Connectable);
        let last = spawn(move || channel.connect().unwrap());
        let threads = connect_services(manager, &SERVICES[..3]);
        host.ready();
        last.join();
        for thread in threads {
            thread.join();
        }
        manager.close_driver();
    });
}

#[test]
fn sleep_keeps_the_channels() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        connect_all(manager, host);
        let channel = manager.channel(HTCS);
        channel.send(b"before").unwrap();
        host.data(HTCS, 0, 0, b"xyz");

        let sleeping = spawn(move || manager.suspend());
        assert_eq!(host.expect_control(SUSPEND + ANSWER), "");
        settle();
        assert!(!sleeping.try_wait());
        // Data stays where it is.
        host.max_data(HTCS, 0x100);
        assert_eq!(host.try_next(), None);
        host.control(SUSPEND, &[]);
        sleeping.join();
        assert_eq!(host.take_log().last(), Some(&"suspend"));
        assert!(!host.is_connected());
        assert_eq!(channel.state(), ChannelState::Connected);
        channel.send(b" after").unwrap();

        manager.resume();
        assert_eq!(host.take_log(), ["resume"]);
        host.plug(true);
        assert_eq!(host.expect_control(RESUME + ANSWER), "");
        assert_eq!(host.try_next(), None);
        host.control(RESUME, &[]);
        let packet = host.expect_packet(DATA, HTCS);
        assert_eq!(
            (packet.offset, packet.body.as_slice()),
            (0, &b"before after"[..])
        );
        let mut out = [0; 3];
        channel.receive(&mut out, ReceiveOption::All).unwrap();
        assert_eq!(&out, b"xyz");
        manager.close_driver();
    });
}

#[test]
fn sleep_without_the_computer() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        for _ in 0..50 {
            manager.notify_power_state(false);
            manager.suspend();
            manager.resume();
            manager.notify_power_state(true);
        }
        // The computer is not ready yet, so the connection ends.
        host.start();
        let sleeping = spawn(move || manager.suspend());
        host.expect_control(DISCONNECT + ANSWER);
        sleeping.join();
        manager.resume();
        host.start();
        manager.close_driver();
        // Nothing is left to do.
        manager.suspend();
        manager.resume();
        manager.close_driver();
    });
}

/// Sends something and returns whether the connection survives it.
fn survives(host: &Host, send: impl FnOnce()) -> bool {
    send();
    settle();
    let is_connected = host.is_connected();
    if is_connected {
        host.control(BEACON_QUERY, &[]);
        while host.next().kind != BEACON_QUERY + ANSWER {}
    }
    is_connected
}

#[test]
fn bad_headers_end_the_connection() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        let mut bad_control = Vec::new();
        for kind in 0..64 {
            let is_known = matches!(
                kind,
                CONNECT | READY | SUSPEND | RESUME | DISCONNECT | BEACON_QUERY
            );
            if !is_known {
                bad_control.push((kind, 1i16, 0u32));
            } else if kind != READY {
                bad_control.push((kind, 1, 1));
            }
            bad_control.push((kind, 0, 0));
            bad_control.push((kind, 2, 0));
        }
        bad_control.push((READY, 1, 0x1001));
        bad_control.push((READY, 1, u32::MAX));
        for (kind, version, size) in bad_control {
            host.plug(true);
            let survived = survives(host, || {
                let mut packet = 0x7882_5637u32.to_le_bytes().to_vec();
                packet.extend([0xAA; 8]);
                packet.extend(size.to_le_bytes());
                packet.extend(version.to_le_bytes());
                packet.extend(kind.to_le_bytes());
                packet.extend([0xAA; 12]);
                host.send_bytes(&packet);
            });
            assert!(!survived, "{kind} {version} {size}");
        }
        for signature in [0u32, 1, 0xA79F_3541, u32::MAX] {
            host.plug(true);
            let survived = survives(host, || {
                host.send_bytes(&signature.to_le_bytes());
                host.send_bytes(&[0; 28]);
            });
            assert!(!survived);
        }
        for (kind, version, size) in [
            (DATA, 4, 0),
            (DATA, 6, 0),
            (DATA, 5, 0x3E001),
            (DATA, 5, u32::MAX),
            (MAX_DATA, 5, 1),
            (MAX_DATA, 0, 0),
            (ERROR, 5, 1),
            (0, 5, 0),
            (27, 5, 0),
        ] {
            host.plug(true);
            let survived = survives(host, || {
                let mut packet = 0xA79F_3540u32.to_le_bytes().to_vec();
                packet.extend([0; 8]);
                packet.extend(size.to_le_bytes());
                packet.extend((version as i16).to_le_bytes());
                packet.extend(kind.to_le_bytes());
                packet.extend([0; 12]);
                host.send_bytes(&packet);
            });
            assert!(!survived, "{kind} {version} {size}");
        }
        manager.close_driver();
    });
}

#[test]
fn packets_that_do_not_fit_are_dropped() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        connect_all(manager, host);
        let channel = manager.channel(HTCS);
        let mut out = [0; 4];

        // A wrong place in the stream and less room than before.
        host.data(HTCS, 1, 10, b"bad!");
        host.max_data(HTCS, 10);
        host.data(HTCS, 0, 9, b"bad!");
        host.max_data(HTCS, 9);
        assert!(survives(host, || host.data(HTCS, 0, 10, b"good")));
        channel.receive(&mut out, ReceiveOption::All).unwrap();
        assert_eq!(&out, b"good");
        assert_eq!(host.expect_packet(MAX_DATA, HTCS).share, 0x1004);
        // A packet that comes twice counts once.
        host.data(HTCS, 0, 10, b"good");
        host.data(HTCS, 4, 10, b"more");
        channel.receive(&mut out, ReceiveOption::All).unwrap();
        assert_eq!(&out, b"more");
        assert_eq!(
            channel.receive(&mut out, ReceiveOption::NonBlocking),
            Err(NON_BLOCKING_RECEIVE_FAILED)
        );
        host.expect_packet(MAX_DATA, HTCS);

        // A channel that does not exist gets one answer at a time.
        let unknown = ChannelKey {
            channel: 0xFFFF,
            reserved: -1,
            module: ModuleId(0xFF),
        };
        host.packet(DATA, 5, unknown, 7, u64::MAX, &[1; 100]);
        host.expect_packet(ERROR, unknown);
        host.packet(ERROR, 0, unknown, 0, 0, &[]);
        assert_eq!(host.try_next(), None);

        // Data that nobody had room for ends the channel.
        host.data(HTCFS, 0, 0, &[0; 0x1000]);
        host.data(HTCFS, 0x1000, 0, &[0; 1]);
        host.expect_packet(ERROR, HTCFS);
        assert_eq!(manager.channel(HTCFS).state(), ChannelState::Disconnected);
        assert_eq!(channel.state(), ChannelState::Connected);

        // So does an error packet.
        host.packet(ERROR, 0, HTCS, 0, 0, &[]);
        settle();
        assert_eq!(channel.state(), ChannelState::Disconnected);
        assert!(survives(host, || ()));
        manager.close_driver();
    });
}

#[test]
fn packets_in_the_wrong_state_disconnect() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        for kind in [READY, SUSPEND, RESUME] {
            host.plug(true);
            host.control(kind, &[]);
            host.expect_control(DISCONNECT + ANSWER);
            // It can go on from there.
            host.control(CONNECT, &[]);
            host.expect_control(CONNECT + ANSWER);
            host.control(CONNECT, &[]);
            host.expect_control(DISCONNECT + ANSWER);
        }
        // Old versions are not supported, and the last version counts.
        for body in [
            r#"{"Prot": 4}"#,
            "{}",
            "",
            "garbage",
            "[[[[",
            r#"{"Prot": 65537}"#,
        ] {
            host.control(CONNECT, &[]);
            host.expect_control(CONNECT + ANSWER);
            host.control(READY, body.as_bytes());
            host.expect_control(DISCONNECT + ANSWER);
        }
        host.control(CONNECT, &[]);
        host.expect_control(CONNECT + ANSWER);
        host.control(READY, br#"{"Prot": 6}"#);
        assert_eq!(host.try_next(), None);
        manager.close_driver();
    });
}

#[test]
fn a_flood_has_a_limit() {
    run(|| {
        let manager = manager!();
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        host.start();
        host.set_capacity(0);
        for index in 0..1000u16 {
            host.control(BEACON_QUERY, &[]);
            host.packet(DATA, 5, ChannelKey::new(ModuleId::HTCS, index), 0, 0, &[]);
            host.control(DISCONNECT, &[]);
            host.control(CONNECT, &[]);
            host.control(CONNECT, &[]);
        }
        settle();
        host.set_capacity(usize::MAX);
        let mut count = 0;
        while host.try_next().is_some() {
            count += 1;
        }
        assert!((60..200).contains(&count), "{count}");
        assert!(host.is_connected());
        manager.close_driver();
    });
}

#[test]
fn limits_of_channels() {
    run(|| {
        let manager = manager!();
        let key = |index| ChannelKey::new(ModuleId::HTCS, index);
        for index in 0..64 {
            manager
                .open(key(index), ChannelConfig::DEFAULT, buffers(1, 1))
                .unwrap();
        }
        let error = manager
            .open(key(64), ChannelConfig::DEFAULT, buffers(1, 2))
            .unwrap_err();
        assert_eq!(error.error, OUT_OF_CHANNEL);
        assert_eq!(error.buffers.send.len(), 2);
        let error = manager
            .open(key(3), ChannelConfig::DEFAULT, buffers(1, 1))
            .unwrap_err();
        assert_eq!(error.error, CHANNEL_ALREADY_EXIST);
        let result = manager.with_data(key(64), ChannelConfig::BULK, &[], |_| Ok(()));
        assert_eq!(result, Err(OUT_OF_CHANNEL));

        assert_eq!(manager.channel(key(3)).close().unwrap().send.len(), 1);
        assert!(manager.channel(key(3)).close().is_none());
        manager
            .with_data(key(64), ChannelConfig::BULK, &[], |channel| {
                assert_eq!(channel.state(), ChannelState::Unconnectable);
                Ok(())
            })
            .unwrap();
        let closed = manager.channel(key(3));
        assert_eq!(closed.connect(), Err(CHANNEL_NOT_EXIST));
        assert_eq!(closed.flush(), Err(CHANNEL_NOT_EXIST));
        assert_eq!(closed.send(&[1]), Err(CHANNEL_NOT_EXIST));
        assert_eq!(
            closed.receive(&mut [0], ReceiveOption::NonBlocking),
            Err(CHANNEL_NOT_EXIST)
        );
        assert_eq!(closed.wait_receive(1, None), Err(CHANNEL_NOT_EXIST));
        assert_eq!(closed.state_event().unwrap_err(), CHANNEL_NOT_EXIST);
        closed.shut_down();
    });
}
