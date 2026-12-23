// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The datagrams with which computers and consoles find each other in a network.

use core::fmt::Write as _;
use core::net::SocketAddrV4;

use ams_util::BufferWriter;
use bytemuck::{Pod, Zeroable, bytes_of};

use crate::control::DeviceInfo;

/// The port of both sides.
pub(super) const PORT: u16 = 20181;

const MAX_BODY_SIZE: usize = 0x100;

/// Bodies of queries can be this large.
pub(super) const MAX_QUERY_SIZE: usize = 0x120;

#[doc(alias = "TmipcHeader")]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub(super) struct Header {
    service_id: u32,
    reserved_00: u32,
    reserved_01: u16,
    reserved_02: u8,
    version: u8,
    data_len: u32,
    reserved: [u32; 4],
}

impl Header {
    pub const SIZE: usize = size_of::<Self>();

    #[doc(alias = "TmipcVersion")]
    const VERSION: u8 = 5;

    #[doc(alias = "BeaconQueryServiceId")]
    const BEACON_QUERY: u32 = 0xB48F_5C51;
    #[doc(alias = "BeaconResponseServiceId")]
    const BEACON_RESPONSE: u32 = 0xA6F7_FA96;
    #[doc(alias = "AutoConnectIpv4RequestServiceId")]
    const AUTO_CONNECT_REQUEST: u32 = 0x834C_775A;

    /// Reads the header of a query and returns the size of its body.
    pub fn read_query(bytes: &[u8; Self::SIZE]) -> Option<usize> {
        let header: Self = bytemuck::pod_read_unaligned(bytes);
        let size = usize::try_from(header.data_len).ok()?;
        (header.version == Self::VERSION
            && header.service_id == Self::BEACON_QUERY
            && size <= MAX_QUERY_SIZE)
            .then_some(size)
    }
}

const _: () = assert!(Header::SIZE == 0x20);

/// A datagram of the console. It has the size that the header says for the body alone, so the last
/// 0x20 bytes of the body are missing. They are zero if the text is not too long.
pub(super) type Datagram = [u8; MAX_BODY_SIZE];

fn make_datagram(
    service_id: u32,
    write: impl FnOnce(&mut BufferWriter<'_>) -> core::fmt::Result,
) -> Datagram {
    let mut datagram = [0; _];
    let (header, body) = datagram.split_at_mut(Header::SIZE);
    header.copy_from_slice(bytes_of(&Header {
        service_id,
        version: Header::VERSION,
        data_len: MAX_BODY_SIZE as u32,
        ..Header::zeroed()
    }));
    // The writer drops what does not fit, and it never fails.
    let _ = write(&mut BufferWriter::new(body));
    datagram
}

/// Answers a query.
#[doc(alias = "MakeBeaconResponsePacket")]
pub(super) fn beacon_response(device: &DeviceInfo) -> Datagram {
    let DeviceInfo {
        hardware_type,
        target_name,
        serial_number,
        firmware_version,
    } = device;
    make_datagram(Header::BEACON_RESPONSE, |body| {
        write!(
            body,
            "{{\r\n  \"Gen\" : 2,\r\n  \"Spec \": \"NX\",\r\n  \
             \"MAC\" : \"00:00:00:00:00:00\",\r\n  \"Conn\" : \"TCP\",\r\n  \
             \"HW\" : \"{hardware_type}\",\r\n  \"Name\" : \"{target_name}\",\r\n  \
             \"SN\" : \"{serial_number}\",\r\n  \"FW\" : \"{firmware_version}\"\r\n}}\r\n"
        )
    })
}

/// Asks a computer to connect to `address`.
#[doc(alias = "MakeAutoConnectIpv4RequestPacket")]
pub(super) fn auto_connect_request(device: &DeviceInfo, address: SocketAddrV4) -> Datagram {
    let hardware_type = &device.hardware_type;
    let (ip, port) = (address.ip(), address.port());
    make_datagram(Header::AUTO_CONNECT_REQUEST, |body| {
        // The serial number is always empty here.
        write!(
            body,
            "{{\r\n  \"Address\" : \"{ip}\",\r\n  \"Port\" : {port},\r\n  \
             \"HW\" : \"{hardware_type}\",\r\n  \"SN\" : \"\"\r\n}}\r\n"
        )
    })
}

#[cfg(test)]
mod tests {
    use core::net::Ipv4Addr;

    use super::*;

    fn query(service_id: u32, version: u8, data_len: u32) -> Option<usize> {
        let header = Header {
            service_id,
            version,
            data_len,
            ..Header::zeroed()
        };
        Header::read_query(bytes_of(&header).try_into().unwrap())
    }

    fn text(datagram: &Datagram) -> &str {
        let body = &datagram[Header::SIZE..];
        let len = body.iter().position(|byte| *byte == 0).unwrap();
        assert!(body[len..].iter().all(|byte| *byte == 0));
        str::from_utf8(&body[..len]).unwrap()
    }

    #[test]
    fn queries() {
        assert_eq!(query(Header::BEACON_QUERY, 5, 0), Some(0));
        assert_eq!(query(Header::BEACON_QUERY, 5, 0x120), Some(0x120));
        assert_eq!(query(Header::BEACON_QUERY, 5, 0x121), None);
        assert_eq!(query(Header::BEACON_QUERY, 5, u32::MAX), None);
        assert_eq!(query(Header::BEACON_QUERY, 4, 0), None);
        assert_eq!(query(Header::BEACON_RESPONSE, 5, 0), None);
    }

    #[test]
    fn answers() {
        let device = DeviceInfo::new("EDEV", "me", "XAW1", "18.0.0");
        let datagram = beacon_response(&device);
        assert_eq!(datagram[..4], [0x96, 0xFA, 0xF7, 0xA6]);
        assert_eq!(datagram[11..16], [5, 0, 1, 0, 0]);
        assert_eq!(
            text(&datagram),
            "{\r\n  \"Gen\" : 2,\r\n  \"Spec \": \"NX\",\r\n  \"MAC\" : \"00:00:00:00:00:00\",\r\n  \
             \"Conn\" : \"TCP\",\r\n  \"HW\" : \"EDEV\",\r\n  \"Name\" : \"me\",\r\n  \
             \"SN\" : \"XAW1\",\r\n  \"FW\" : \"18.0.0\"\r\n}\r\n"
        );
        let address = SocketAddrV4::new(Ipv4Addr::new(192, 168, 0, 7), 20180);
        assert_eq!(
            text(&auto_connect_request(&device, address)),
            "{\r\n  \"Address\" : \"192.168.0.7\",\r\n  \"Port\" : 20180,\r\n  \
             \"HW\" : \"EDEV\",\r\n  \"SN\" : \"\"\r\n}\r\n"
        );
        // Long names are cut off.
        let name = std::string::String::from("x").repeat(100);
        let device = DeviceInfo::new(&name, &name, &name, &name);
        assert_eq!(text(&beacon_response(&device)).len(), 0xE0 - 1);
    }
}
