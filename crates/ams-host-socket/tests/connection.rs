// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sends data in both directions.

mod common;

use ams_host_socket::HostSockets;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_svc_user::simulation;

use common::Computer;

static MODULE: ThreadStorage<0x4000> = ThreadStorage::new();

#[test]
fn sends_and_receives_all_data() {
    simulation::run(|| {
        let computer = Computer::default();
        let sockets = computer.clone();
        let module = MODULE
            .spawn(&ThreadOptions::new("module", 16), move || {
                let listener = sockets.bind("port").unwrap();
                assert!(listener.listen());
                let connection = listener.accept().unwrap();
                let mut data = [0; 2500];
                assert!(connection.receive_exact(&mut data));
                assert!(connection.send_all(&data));
                assert!(connection.send_all(&[]));
                // The computer closes the connection in the middle of this.
                assert!(!connection.receive_exact(&mut data));
                assert!(!connection.send_all(&data));
                listener.close();
                assert!(listener.accept().is_none());
            })
            .unwrap();

        let socket = computer.connect("port");
        let data: Vec<u8> = (0..2500).map(|index| (index % 251) as u8).collect();
        socket.send(&data[..1200]);
        socket.send(&data[1200..]);
        assert_eq!(socket.receive(data.len()), data);
        socket.send(&data[..100]);
        socket.close();
        module.join();
    });
}
