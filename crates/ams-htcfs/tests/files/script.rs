// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The service for files, and a computer that a script plays.

use ams_htcfs::*;
use ams_htclow::{ChannelKey, DriverType, Manager, ModuleId};
use ams_htclow_mock::*;
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_sf::{Cmif, Interface, Object, Session};

pub const GET_ENTRY_TYPE: u16 = 16;
pub const OPEN_FILE: u16 = 32;
pub const CLOSE_FILE: u16 = 33;
pub const GET_PRIORITY_FOR_FILE: u16 = 34;
pub const SET_PRIORITY_FOR_FILE: u16 = 35;
pub const CREATE_FILE: u16 = 36;
pub const DELETE_FILE: u16 = 37;
pub const RENAME_FILE: u16 = 38;
pub const FILE_EXISTS: u16 = 39;
pub const READ_FILE: u16 = 40;
pub const WRITE_FILE: u16 = 41;
pub const FLUSH_FILE: u16 = 42;
pub const GET_FILE_TIME_STAMP: u16 = 43;
pub const GET_FILE_SIZE: u16 = 44;
pub const SET_FILE_SIZE: u16 = 45;
pub const READ_FILE_LARGE: u16 = 46;
pub const WRITE_FILE_LARGE: u16 = 47;
pub const OPEN_DIRECTORY: u16 = 48;
pub const CLOSE_DIRECTORY: u16 = 49;
pub const GET_PRIORITY_FOR_DIRECTORY: u16 = 50;
pub const SET_PRIORITY_FOR_DIRECTORY: u16 = 51;
pub const CREATE_DIRECTORY: u16 = 52;
pub const DELETE_DIRECTORY: u16 = 53;
pub const RENAME_DIRECTORY: u16 = 54;
pub const DIRECTORY_EXISTS: u16 = 55;
pub const READ_DIRECTORY: u16 = 56;
pub const GET_ENTRY_COUNT: u16 = 57;
pub const GET_WORKING_DIRECTORY_SIZE: u16 = 59;
pub const GET_CASE_SENSITIVE_PATH: u16 = 60;
pub const GET_DISK_FREE_SPACE: u16 = 61;
pub const READ_DIRECTORY_LARGE: u16 = 62;

/// The channel for data that does not fit into a packet.
pub const FILE_DATA: ChannelKey = ChannelKey::new(ModuleId::HTCFS, 1);

const OTHERS: [ChannelKey; 3] = [HTCS, HTCMISC_CLIENT, HTCMISC_SERVER];

pub struct Fixture {
    pub manager: &'static Manager,
    host: &'static Host,
    pub client: &'static Client,
    pub object: &'static FileManager,
    server: &'static FileServer,
    threads: Vec<JoinHandle>,
}

impl Fixture {
    pub fn new(
        manager: &'static Manager,
        client: &'static Client,
        objects: &'static FileObjects,
    ) -> Self {
        let host = Host::new(DriverType::Usb);
        manager.open_driver(host, &device()).unwrap();
        client.start();
        let server = shared(FileServer::new());
        let threads = (0..2)
            .map(|_| {
                let storage = shared(ThreadStorage::<0x8000>::new());
                let options = ThreadOptions::new("server", 16);
                storage.spawn(&options, || server.run()).unwrap()
            })
            .collect();
        Self {
            manager,
            host,
            client,
            object: shared(FileManager::new(client, objects)),
            server,
            threads,
        }
    }

    pub fn session<I: Interface<Protocol = Cmif> + ?Sized>(&self, object: Object<I>) -> Session {
        Session::new(self.server.connect(object).unwrap()).unwrap()
    }

    /// Plugs in a computer that has not agreed on a version yet.
    pub fn plug_in(&self) -> Script {
        Script {
            computer: Computer::connect(self.manager, self.host, &OTHERS),
        }
    }

    pub fn connect(&self) -> Script {
        let mut script = self.plug_in();
        script.agree(1);
        script
    }

    pub fn close(self) {
        self.server.request_stop();
        for thread in self.threads {
            thread.join();
        }
        self.client.stop();
        self.manager.close_driver();
    }
}

macro_rules! fixture {
    () => {{
        static MEMORY: ClientMemory = ClientMemory::new();
        static OBJECTS: FileObjects = FileObjects::new();
        let manager = ams_htclow_mock::manager!();
        let client = ams_htclow_mock::shared(Client::new(manager, &MEMORY));
        Fixture::new(manager, client, &OBJECTS)
    }};
}
pub(crate) use fixture;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePacket {
    pub protocol: i16,
    pub version: i16,
    pub category: u16,
    pub kind: u16,
    /// This can be different from the real size.
    pub body_size: i64,
    pub params: [i64; 5],
    pub body: Vec<u8>,
}

impl FilePacket {
    pub fn answer(&self, params: &[i64], body: &[u8]) -> Self {
        Self {
            category: 1,
            body_size: body.len() as i64,
            params: fill(params),
            body: body.into(),
            ..self.clone()
        }
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(self.protocol.to_le_bytes());
        bytes.extend(self.version.to_le_bytes());
        bytes.extend(self.category.to_le_bytes());
        bytes.extend(self.kind.to_le_bytes());
        bytes.extend(self.body_size.to_le_bytes());
        bytes.extend(self.params.iter().flat_map(|param| param.to_le_bytes()));
        bytes.extend([0; 8]);
        bytes.extend(&self.body);
        bytes
    }
}

fn fill(params: &[i64]) -> [i64; 5] {
    let mut all = [0; 5];
    all[..params.len()].copy_from_slice(params);
    all
}

/// The program on the computer.
pub struct Script {
    pub computer: Computer,
}

impl Script {
    pub fn next(&mut self) -> FilePacket {
        let header = self.computer.read(HTCFS, 0x40);
        let i16_at = |at: usize| i16::from_le_bytes(header[at..][..2].try_into().unwrap());
        let i64_at = |at: usize| i64::from_le_bytes(header[at..][..8].try_into().unwrap());
        assert_eq!(i64_at(0x38), 0);
        let body_size = i64_at(8);
        FilePacket {
            protocol: i16_at(0),
            version: i16_at(2),
            category: i16_at(4) as u16,
            kind: i16_at(6) as u16,
            body_size,
            params: std::array::from_fn(|index| i64_at(0x10 + 8 * index)),
            body: self.computer.read(HTCFS, body_size as usize),
        }
    }

    pub fn send(&mut self, packet: &FilePacket) {
        self.computer.write(HTCFS, &packet.to_bytes());
    }

    /// Waits for a request of version 1.
    pub fn expect(&mut self, kind: u16, params: &[i64], body: &[u8]) -> FilePacket {
        let packet = self.next();
        assert_eq!(
            (packet.protocol, packet.version, packet.category),
            (1, 1, 0)
        );
        assert_eq!((packet.kind, packet.params), (kind, fill(params)));
        assert!(packet.body == body);
        packet
    }

    /// Waits for a request without a body and answers it.
    pub fn answer(&mut self, kind: u16, params: &[i64], result: &[i64], body: &[u8]) {
        self.answer_body(kind, params, &[], result, body);
    }

    pub fn answer_body(
        &mut self,
        kind: u16,
        params: &[i64],
        request: &[u8],
        result: &[i64],
        body: &[u8],
    ) {
        let packet = self.expect(kind, params, request);
        self.send(&packet.answer(result, body));
    }

    /// Agrees on a version if the console asks for the lower one of `max_version` and 1.
    pub fn agree(&mut self, max_version: i16) {
        let packet = self.next();
        assert_eq!((packet.version, packet.kind), (0, 0));
        assert_eq!(packet.params, [0; 5]);
        self.send(&packet.answer(&[0, max_version.into()], &[]));
        let packet = self.next();
        assert_eq!((packet.version, packet.kind), (0, 1));
        assert_eq!(packet.params, fill(&[max_version.min(1).into()]));
        self.send(&packet.answer(&[0], &[]));
        settle();
    }
}
