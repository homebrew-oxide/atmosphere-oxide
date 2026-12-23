// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The packets about the connection itself.

mod json;
mod service_list;
mod state;

use core::fmt::{self, Write as _};
use core::ops::Deref;

use ams_results::Result;
use ams_results::htclow::{HTCCTRL_RECEIVE_UNEXPECTED_PACKET, OUT_OF_MEMORY, PROTOCOL_ERROR};
use ams_util::{BufferWriter, TinyMt};

pub(crate) use state::{State, StateMachine};

use crate::mux::Mux;
use crate::packet::{ControlHeader, ControlType};
use crate::queue::Queue;
use crate::signals::Signals;
use crate::types::{DriverType, PROTOCOL_VERSION};
use service_list::{ServiceList, write_service_list};

/// Text of at most 63 bytes.
#[derive(Clone, Copy)]
pub(crate) struct Name {
    bytes: [u8; Self::MAX_LEN],
    len: usize,
}

impl Name {
    const MAX_LEN: usize = 0x3F;

    const EMPTY: Self = Self {
        bytes: [0; Self::MAX_LEN],
        len: 0,
    };

    fn new(text: &str) -> Self {
        let mut name = Self::EMPTY;
        name.len = text.floor_char_boundary(Self::MAX_LEN);
        name.bytes[..name.len].copy_from_slice(&text.as_bytes()[..name.len]);
        name
    }
}

impl Deref for Name {
    type Target = str;

    fn deref(&self) -> &str {
        str::from_utf8(&self.bytes[..self.len]).unwrap_or_default()
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self)
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

/// What the computer shows about the console.
#[doc(alias = "SettingsHolder")]
#[derive(Clone, Copy, Debug)]
pub struct DeviceInfo {
    pub(crate) hardware_type: Name,
    pub(crate) target_name: Name,
    pub(crate) serial_number: Name,
    pub(crate) firmware_version: Name,
}

impl DeviceInfo {
    /// Uses the first 63 bytes of each.
    ///
    /// The type of the hardware is the first configuration ID from the factory. The name of the
    /// console is the setting `target_manager!device_name`.
    pub fn new(
        hardware_type: &str,
        target_name: &str,
        serial_number: &str,
        firmware_version: &str,
    ) -> Self {
        let hardware_type = match hardware_type {
            "" => "Unknown",
            name => name,
        };
        Self {
            hardware_type: Name::new(hardware_type),
            target_name: Name::new(target_name),
            serial_number: Name::new(serial_number),
            firmware_version: Name::new(firmware_version),
        }
    }

    pub(crate) const fn empty() -> Self {
        Self {
            hardware_type: Name::EMPTY,
            target_name: Name::EMPTY,
            serial_number: Name::EMPTY,
            firmware_version: Name::EMPTY,
        }
    }
}

/// A packet that waits for the driver.
#[derive(Clone, Copy, Debug)]
struct Pending {
    sequence_id: u32,
    message: Message,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Message {
    Connect,
    Ready,
    Suspend,
    Resume,
    Disconnect,
    BeaconResponse,
    Information { is_awake: bool },
}

impl Message {
    const fn packet_type(self) -> ControlType {
        match self {
            Self::Connect => ControlType::CONNECT_FROM_TARGET,
            Self::Ready => ControlType::READY_FROM_TARGET,
            Self::Suspend => ControlType::SUSPEND_FROM_TARGET,
            Self::Resume => ControlType::RESUME_FROM_TARGET,
            Self::Disconnect => ControlType::DISCONNECT_FROM_TARGET,
            Self::BeaconResponse => ControlType::BEACON_RESPONSE,
            Self::Information { .. } => ControlType::INFORMATION_FROM_TARGET,
        }
    }
}

/// How many packets can wait for the driver.
const MAX_PENDING: usize = 32;

/// How many of these can be answers, so a computer that asks without reading leaves room for the
/// packets of the console.
const MAX_ANSWERS: usize = 16;

/// More than one of these at a time changes nothing.
const MAX_DISCONNECTS: usize = 4;

#[doc(alias = "HtcctrlService")]
#[derive(Debug)]
pub(crate) struct Control {
    device: DeviceInfo,
    driver_type: DriverType,
    #[doc(alias = "HtcctrlPacketFactory")]
    next_sequence_id: u32,
    /// These go in front of the others.
    #[doc(alias = "HtcctrlSendBuffer")]
    disconnects: Queue<Pending, MAX_DISCONNECTS>,
    pending: Queue<Pending, MAX_PENDING>,
    version: i16,
}

impl Control {
    pub const fn new() -> Self {
        Self {
            device: DeviceInfo::empty(),
            driver_type: DriverType::Unknown,
            next_sequence_id: 0,
            disconnects: Queue::new(),
            pending: Queue::new(),
            version: PROTOCOL_VERSION,
        }
    }

    /// Chooses the first sequence number.
    pub fn seed(&mut self, tick: u64) {
        let seeds = [tick as u32, (tick >> 32) as u32];
        self.next_sequence_id = TinyMt::from_seeds(&seeds).next_u32();
    }

    pub const fn device(&self) -> DeviceInfo {
        self.device
    }

    pub const fn set_device(&mut self, device: DeviceInfo) {
        self.device = device;
    }

    pub const fn set_driver_type(&mut self, driver_type: DriverType) {
        self.driver_type = driver_type;
    }

    pub const fn driver_type(&self) -> DriverType {
        self.driver_type
    }

    /// Queues a packet and returns whether there was room for it.
    fn send(&mut self, signals: &Signals, message: Message) -> bool {
        let packet = Pending {
            sequence_id: self.next_sequence_id,
            message,
        };
        let was_queued = match message {
            Message::Disconnect => self.disconnects.push(packet),
            Message::Connect | Message::BeaconResponse => {
                self.pending.len() < MAX_ANSWERS && self.pending.push(packet)
            }
            _ => self.pending.push(packet),
        };
        if was_queued {
            self.next_sequence_id = self.next_sequence_id.wrapping_add(1);
            signals.control.signal();
        }
        was_queued
    }

    #[doc(alias = "CheckReceivedHeader")]
    pub fn check_header(header: &ControlHeader) -> Result {
        let max_body_size = match header.packet_type {
            ControlType::CONNECT_FROM_HOST
            | ControlType::SUSPEND_FROM_HOST
            | ControlType::RESUME_FROM_HOST
            | ControlType::DISCONNECT_FROM_HOST
            | ControlType::BEACON_QUERY => 0,
            ControlType::READY_FROM_HOST => ControlHeader::MAX_BODY_SIZE,
            _ => return Err(PROTOCOL_ERROR),
        };
        if header.version != ControlHeader::VERSION || header.body_size as usize > max_body_size {
            return Err(PROTOCOL_ERROR);
        }
        Ok(())
    }

    #[doc(alias = "ProcessReceivePacket")]
    pub fn process_packet(
        &mut self,
        mux: &mut Mux,
        signals: &Signals,
        header: &ControlHeader,
        body: &[u8],
    ) -> Result {
        let next = match header.packet_type {
            ControlType::CONNECT_FROM_HOST => State::SentConnectFromHost,
            ControlType::READY_FROM_HOST => {
                let list = ServiceList::parse(body);
                // Without a version in the packet the last one counts.
                self.version = list.version.unwrap_or(self.version);
                mux.machine.set_supported(list.channels());
                if self.version < PROTOCOL_VERSION {
                    return self.process_unexpected_packet(mux, signals);
                }
                self.version = PROTOCOL_VERSION;
                mux.set_version(PROTOCOL_VERSION);
                State::SentReadyFromHost
            }
            ControlType::SUSPEND_FROM_HOST => State::EnterSleep,
            ControlType::RESUME_FROM_HOST => {
                if mux.machine.state() != State::SentResumeFromTarget {
                    return self.process_unexpected_packet(mux, signals);
                }
                State::Ready
            }
            ControlType::DISCONNECT_FROM_HOST => {
                return Self::set_state(mux, signals, State::Disconnected);
            }
            ControlType::BEACON_QUERY => {
                return if self.send(signals, Message::BeaconResponse) {
                    Ok(())
                } else {
                    Err(OUT_OF_MEMORY)
                };
            }
            _ => return self.process_unexpected_packet(mux, signals),
        };
        if Self::set_state(mux, signals, next).is_err() {
            return self.process_unexpected_packet(mux, signals);
        }
        match next {
            State::SentConnectFromHost if !self.send(signals, Message::Connect) => {
                Err(OUT_OF_MEMORY)
            }
            State::SentReadyFromHost => {
                self.try_ready(mux, signals);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    #[doc(alias = "ProcessReceiveUnexpectedPacket")]
    fn process_unexpected_packet(&mut self, mux: &mut Mux, signals: &Signals) -> Result {
        Self::set_state(mux, signals, State::Error)?;
        self.send(signals, Message::Disconnect);
        Err(HTCCTRL_RECEIVE_UNEXPECTED_PACKET)
    }

    /// Changes the state and tells the channels.
    #[doc(alias = "ReflectState")]
    fn set_state(mux: &mut Mux, signals: &Signals, next: State) -> Result {
        if mux.machine.set_state(next)? {
            if mux.machine.has_connected_changed() {
                mux.update_channels(signals);
            }
            if mux.machine.has_sleeping_changed() {
                mux.update_sleep(signals);
            }
        }
        Ok(())
    }

    /// Answers the ready packet of the computer when all service channels wait for that.
    pub fn try_ready(&mut self, mux: &mut Mux, signals: &Signals) {
        if mux.machine.can_send_ready() && self.send(signals, Message::Ready) {
            mux.machine.set_checked();
        }
    }

    /// Takes the next packet and writes its body to `body`.
    #[doc(alias = "QuerySendPacket")]
    pub fn next_packet(&mut self, body: &mut [u8]) -> Option<ControlHeader> {
        let Pending {
            sequence_id,
            message,
        } = self.disconnects.pop().or_else(|| self.pending.pop())?;
        let has_body = matches!(
            message,
            Message::Connect
                | Message::Ready
                | Message::BeaconResponse
                | Message::Information { .. }
        );
        let body_size = if has_body {
            let mut writer = BufferWriter::new(&mut body[..ControlHeader::MAX_BODY_SIZE]);
            // The writer drops what does not fit, and it never fails.
            let _ = self.write_body(message, &mut writer);
            // The zero at the end is a part of the body.
            writer.as_bytes().len() + 1
        } else {
            0
        };
        Some(ControlHeader::new(
            message.packet_type(),
            sequence_id,
            body_size as u32,
        ))
    }

    fn write_body(&self, message: Message, out: &mut BufferWriter<'_>) -> fmt::Result {
        match message {
            Message::Connect | Message::BeaconResponse => {
                let DeviceInfo {
                    hardware_type,
                    target_name,
                    serial_number,
                    firmware_version,
                } = &self.device;
                let connection = self.driver_type.connection_name();
                write!(
                    out,
                    "{{\r\n  \"Spec\" : \"NX\",\r\n  \"Conn\" : \"{connection}\",\r\n  \
                     \"HW\" : \"{hardware_type}\",\r\n  \"Name\" : \"{target_name}\",\r\n  \
                     \"SN\" : \"{serial_number}\",\r\n  \"FW\" : \"{firmware_version}\",\r\n  \
                     \"Prot\" : \"{PROTOCOL_VERSION}\"\r\n}}\r\n"
                )
            }
            Message::Ready => write_service_list(out),
            Message::Information { is_awake } => {
                let status = if is_awake { "Awake" } else { "Asleep" };
                write!(out, "{{\r\n  \"Status\" : \"{status}\"\r\n}}\r\n")
            }
            Message::Suspend | Message::Resume | Message::Disconnect => Ok(()),
        }
    }

    /// Follows a packet from [`Self::next_packet`], just before the driver gets it.
    #[doc(alias = "RemovePacket")]
    pub fn on_send(mux: &mut Mux, signals: &Signals, header: &ControlHeader) {
        let next = match header.packet_type {
            ControlType::CONNECT_FROM_TARGET => State::Connected,
            ControlType::READY_FROM_TARGET => {
                if mux.machine.state() == State::SentReadyFromHost {
                    let _ = Self::set_state(mux, signals, State::Ready);
                }
                mux.update_channels(signals);
                return;
            }
            ControlType::SUSPEND_FROM_TARGET => State::SentSuspendFromTarget,
            ControlType::RESUME_FROM_TARGET => State::SentResumeFromTarget,
            ControlType::DISCONNECT_FROM_TARGET => State::Disconnected,
            _ => return,
        };
        // The connection can have ended since the packet was made. Then the packet is late, and the
        // computer will notice it.
        let _ = Self::set_state(mux, signals, next);
    }

    /// Starts to end the connection. Returns whether there is one, which ends later.
    pub fn begin_disconnect(&mut self, mux: &Mux, signals: &Signals) -> bool {
        let is_needed = mux.machine.needs_disconnection();
        if is_needed {
            self.send(signals, Message::Disconnect);
        }
        is_needed
    }

    /// Asks the computer to keep the connection during sleep. Returns whether it is asked.
    pub fn begin_suspend(&mut self, mux: &Mux, signals: &Signals) -> bool {
        mux.machine.state() == State::Ready && self.send(signals, Message::Suspend)
    }

    pub fn resume(&mut self, mux: &Mux, signals: &Signals) {
        if matches!(mux.machine.state(), State::Sleep | State::ExitSleep) {
            self.send(signals, Message::Resume);
        }
    }

    #[doc(alias = "NotifyAwake")]
    #[doc(alias = "NotifyAsleep")]
    #[doc(alias = "SendInformation")]
    pub fn notify_power_state(&mut self, mux: &Mux, signals: &Signals, is_awake: bool) {
        if mux.machine.needs_information() {
            self.send(signals, Message::Information { is_awake });
        }
    }

    #[doc(alias = "NotifyDriverConnected")]
    pub fn on_driver_connected(mux: &mut Mux, signals: &Signals) -> Result {
        let next = match mux.machine.state() {
            State::Sleep => State::ExitSleep,
            _ => State::DriverConnected,
        };
        Self::set_state(mux, signals, next)
    }

    #[doc(alias = "NotifyDriverDisconnected")]
    pub fn on_driver_disconnected(mux: &mut Mux, signals: &Signals) -> Result {
        let next = match mux.machine.state() {
            State::EnterSleep => State::Sleep,
            _ => State::DriverDisconnected,
        };
        Self::set_state(mux, signals, next)
    }
}
