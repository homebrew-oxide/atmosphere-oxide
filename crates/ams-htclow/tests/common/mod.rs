// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A driver in memory and the computer at its other end.

#![allow(dead_code, unused_imports, unused_macros)]

use std::collections::VecDeque;

use ams_htclow::{ChannelKey, DeviceInfo, Driver, DriverType, Manager, ModuleId};
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage, sleep};
use ams_os::{ConditionVariable, Event, Mutex};
use ams_results::Result;
use ams_results::htclow::{CANCELLED, USB_DRIVER_RECEIVE_ERROR, USB_DRIVER_SEND_ERROR};
use ams_util::TimeSpan;

pub const CONNECT: u16 = 16;
pub const READY: u16 = 18;
pub const SUSPEND: u16 = 20;
pub const RESUME: u16 = 22;
pub const DISCONNECT: u16 = 24;
pub const BEACON_QUERY: u16 = 28;
/// What the console sends for each of these is one higher.
pub const ANSWER: u16 = 1;
pub const INFORMATION: u16 = 33;

pub const DATA: u16 = 24;
pub const MAX_DATA: u16 = 25;
pub const ERROR: u16 = 26;

pub const HTCFS: ChannelKey = ChannelKey::new(ModuleId::HTCFS, 0);
pub const HTCMISC_CLIENT: ChannelKey = ChannelKey::new(ModuleId::HTCMISC, 1);
pub const HTCMISC_SERVER: ChannelKey = ChannelKey::new(ModuleId::HTCMISC, 2);
pub const HTCS: ChannelKey = ChannelKey::new(ModuleId::HTCS, 0);

pub const READY_BODY: &str = r#"{"Chan": ["1:0:0", "3:0:1", "3:0:2", "4:0:0"], "Prot": 5}"#;

#[derive(Default)]
struct Wire {
    is_plugged_in: bool,
    is_connected: bool,
    is_cancelled: bool,
    to_console: VecDeque<u8>,
    to_host: VecDeque<u8>,
    /// How many bytes `to_host` can have.
    capacity: usize,
    log: Vec<&'static str>,
}

/// Both the driver and the computer.
pub struct Host {
    wire: Mutex<Wire>,
    changed: ConditionVariable,
    driver_type: DriverType,
}

/// A packet from the console.
#[derive(Debug, PartialEq, Eq)]
pub struct Packet {
    pub is_control: bool,
    pub kind: u16,
    pub version: i16,
    /// The offset, or the sequence number of a control packet.
    pub offset: u32,
    pub channel: ChannelKey,
    pub share: u64,
    pub body: Vec<u8>,
}

impl Host {
    pub fn new(driver_type: DriverType) -> &'static Self {
        shared(Self {
            wire: Mutex::new(Wire {
                capacity: usize::MAX,
                ..Wire::default()
            }),
            changed: ConditionVariable::new(),
            driver_type,
        })
    }

    fn update<R>(&self, f: impl FnOnce(&mut Wire) -> R) -> R {
        let result = f(&mut self.wire.lock());
        self.changed.notify_all();
        result
    }

    /// Plugs the cable in, or pulls it out.
    pub fn plug(&self, is_plugged_in: bool) {
        self.update(|wire| {
            wire.is_plugged_in = is_plugged_in;
            if !is_plugged_in {
                wire.is_connected = false;
                wire.to_console.clear();
                wire.to_host.clear();
            }
        });
    }

    pub fn set_capacity(&self, capacity: usize) {
        self.update(|wire| wire.capacity = capacity);
    }

    pub fn take_log(&self) -> Vec<&'static str> {
        self.update(|wire| std::mem::take(&mut wire.log))
    }

    pub fn is_connected(&self) -> bool {
        self.wire.lock().is_connected
    }

    pub fn send_bytes(&self, bytes: &[u8]) {
        self.update(|wire| wire.to_console.extend(bytes));
    }

    pub fn control(&self, kind: u16, body: &[u8]) {
        let mut packet = 0x7882_5637u32.to_le_bytes().to_vec();
        packet.extend([0; 8]);
        packet.extend((body.len() as u32).to_le_bytes());
        packet.extend(1i16.to_le_bytes());
        packet.extend(kind.to_le_bytes());
        packet.extend([0; 12]);
        packet.extend(body);
        self.send_bytes(&packet);
    }

    pub fn packet(
        &self,
        kind: u16,
        version: i16,
        key: ChannelKey,
        offset: u32,
        share: u64,
        body: &[u8],
    ) {
        let mut packet = 0xA79F_3540u32.to_le_bytes().to_vec();
        packet.extend(offset.to_le_bytes());
        packet.extend([0; 4]);
        packet.extend((body.len() as u32).to_le_bytes());
        packet.extend(version.to_le_bytes());
        packet.extend(kind.to_le_bytes());
        packet.extend(key.channel.to_le_bytes());
        packet.extend([key.reserved as u8, key.module.0]);
        packet.extend(share.to_le_bytes());
        packet.extend(body);
        self.send_bytes(&packet);
    }

    pub fn data(&self, key: ChannelKey, offset: u32, share: u64, body: &[u8]) {
        self.packet(DATA, 5, key, offset, share, body);
    }

    pub fn max_data(&self, key: ChannelKey, share: u64) {
        self.packet(MAX_DATA, 5, key, 0, share, &[]);
    }

    fn read<const N: usize>(&self) -> [u8; N] {
        self.read_vec(N).try_into().unwrap()
    }

    fn read_vec(&self, size: usize) -> Vec<u8> {
        let mut wire = self.wire.lock();
        let mut bytes = Vec::new();
        while bytes.len() < size {
            let count = (size - bytes.len()).min(wire.to_host.len());
            bytes.extend(wire.to_host.drain(..count));
            self.changed.notify_all();
            if bytes.len() < size {
                assert!(wire.is_plugged_in, "the cable is gone");
                self.changed.wait(&mut wire);
            }
        }
        bytes
    }

    /// Waits for the next packet of the console.
    pub fn next(&self) -> Packet {
        let signature = u32::from_le_bytes(self.read());
        let is_control = match signature {
            0x7882_5637 => true,
            0xA79F_3540 => false,
            _ => panic!("bad signature {signature:#x}"),
        };
        let offset = u32::from_le_bytes(self.read());
        assert_eq!(self.read(), [0; 4]);
        let body_size = u32::from_le_bytes(self.read());
        let version = i16::from_le_bytes(self.read());
        let kind = u16::from_le_bytes(self.read());
        let channel = u16::from_le_bytes(self.read());
        let [reserved, module] = self.read();
        let share = u64::from_le_bytes(self.read());
        Packet {
            is_control,
            kind,
            version,
            offset,
            channel: ChannelKey {
                channel,
                reserved: reserved as i8,
                module: ModuleId(module),
            },
            share,
            body: self.read_vec(body_size as usize),
        }
    }

    /// Returns the next packet if there is one after a while.
    pub fn try_next(&self) -> Option<Packet> {
        settle();
        let is_empty = self.wire.lock().to_host.is_empty();
        (!is_empty).then(|| self.next())
    }

    /// Waits for a packet about the connection and returns its body as text.
    pub fn expect_control(&self, kind: u16) -> String {
        let packet = self.next();
        assert!(packet.is_control, "{packet:?}");
        assert_eq!((packet.kind, packet.version), (kind, 1));
        assert_eq!(
            (packet.share, packet.channel),
            (0, ChannelKey::new(ModuleId(0), 0))
        );
        let mut body = packet.body;
        if !body.is_empty() {
            assert_eq!(body.pop(), Some(0));
        }
        String::from_utf8(body).unwrap()
    }

    pub fn expect_packet(&self, kind: u16, key: ChannelKey) -> Packet {
        let packet = self.next();
        assert_eq!(
            (packet.is_control, packet.kind, packet.channel),
            (false, kind, key),
            "{packet:?}"
        );
        assert_eq!(packet.version, if kind == ERROR { 0 } else { 5 });
        packet
    }

    /// Plugs in and does the first part of the handshake.
    pub fn start(&self) {
        self.plug(true);
        self.control(CONNECT, &[]);
        self.expect_control(CONNECT + ANSWER);
    }

    /// Does the second part of the handshake, for which all service channels must connect.
    pub fn ready(&self) {
        self.control(READY, READY_BODY.as_bytes());
        self.expect_control(READY + ANSWER);
    }

    fn call(&self, name: &'static str) {
        self.update(|wire| wire.log.push(name));
    }
}

impl Driver for Host {
    fn driver_type(&self) -> DriverType {
        self.driver_type
    }

    fn open(&'static self, _: &DeviceInfo) -> Result {
        self.call("open");
        Ok(())
    }

    fn close(&self) {
        self.call("close");
    }

    fn connect(&self, cancel: &Event) -> Result {
        loop {
            {
                let mut wire = self.wire.lock();
                if cancel.try_wait() {
                    return Err(CANCELLED);
                }
                if wire.is_plugged_in {
                    wire.is_connected = true;
                    wire.is_cancelled = false;
                    wire.log.push("connect");
                    return Ok(());
                }
            }
            cancel.wait_timeout(TimeSpan::from_millis(1));
        }
    }

    fn shut_down(&self) {
        self.update(|wire| {
            wire.is_connected = false;
            // A new connection needs a new cable.
            wire.is_plugged_in = false;
            wire.to_console.clear();
            wire.log.push("shut_down");
        });
    }

    fn send(&self, data: &[u8]) -> Result {
        let mut wire = self.wire.lock();
        while wire.to_host.len() + data.len() > wire.capacity {
            if wire.is_cancelled || !wire.is_connected {
                return Err(USB_DRIVER_SEND_ERROR);
            }
            self.changed.wait(&mut wire);
        }
        if wire.is_cancelled || !wire.is_connected {
            return Err(USB_DRIVER_SEND_ERROR);
        }
        wire.to_host.extend(data);
        self.changed.notify_all();
        Ok(())
    }

    fn receive(&self, data: &mut [u8]) -> Result {
        let mut wire = self.wire.lock();
        while wire.to_console.len() < data.len() {
            if wire.is_cancelled || !wire.is_connected {
                return Err(USB_DRIVER_RECEIVE_ERROR);
            }
            self.changed.wait(&mut wire);
        }
        let received = wire.to_console.drain(..data.len());
        data.copy_from_slice(&received.collect::<Vec<_>>());
        Ok(())
    }

    fn cancel(&self) {
        self.update(|wire| wire.is_cancelled = true);
    }

    fn suspend(&self) {
        self.call("suspend");
    }

    fn resume(&'static self, _: &DeviceInfo) {
        self.call("resume");
    }
}

pub fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

pub fn spawn(main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage = shared(ThreadStorage::<0x4000>::new());
    storage
        .spawn(&ThreadOptions::new("test", 16), main)
        .unwrap()
}

/// Waits until nothing moves anymore.
pub fn settle() {
    sleep(TimeSpan::from_millis(50));
}

pub fn device() -> DeviceInfo {
    DeviceInfo::new("EDEV", "my console", "XAW1", "18.0.0")
}

pub fn buffers(receive: usize, send: usize) -> ams_htclow::Buffers {
    ams_htclow::Buffers {
        receive: vec![0; receive].leak(),
        send: vec![0; send].leak(),
    }
}

/// Opens and connects channels on their own threads, as the services do.
pub fn connect_services(manager: &'static Manager, keys: &[ChannelKey]) -> Vec<JoinHandle> {
    keys.iter()
        .map(|&key| {
            let channel = manager
                .open(key, Default::default(), buffers(0x1000, 0x1000))
                .unwrap();
            spawn(move || channel.connect().unwrap())
        })
        .collect()
}

/// A manager of its own for every place in the code.
macro_rules! manager {
    () => {{
        static MEMORY: ams_htclow::ManagerMemory = ams_htclow::ManagerMemory::new();
        static MANAGER: ams_htclow::Manager = ams_htclow::Manager::new(&MEMORY);
        &MANAGER
    }};
}
pub(crate) use manager;
