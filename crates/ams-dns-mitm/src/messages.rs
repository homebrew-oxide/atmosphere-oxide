// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The form in which the resolver sends the structures of `netdb.h`.
//!
//! Numbers are big endian. Addresses and ports are already big endian in the structures, and go
//! through the conversion again, so they come out in little endian.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::net::Ipv4Addr;

#[doc(alias("AddrInfoMagic", "AresMagic"))]
const MAGIC: u32 = 0xBEEF_CAFE;
pub(crate) const AF_UNSPEC: u32 = 0;
pub(crate) const AF_INET: u32 = 2;
const SOCK_STREAM: u32 = 1;
const IPPROTO_TCP: u32 = 6;

/// The size of an empty entry in a list of addresses.
const MIN_ENTRY_SIZE: usize = 33;
const HINTS_SIZE: usize = 20;
/// The size of `sockaddr_in`, in memory and in a message.
const ADDRESS_SIZE: usize = 16;

/// Why there is no answer, with the numbers of `netdb.h` on the console.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub(crate) enum LookupError {
    Fail = 4,
    Family = 5,
    Memory = 6,
    Service = 9,
}

/// An address and a port.
#[doc(alias = "sockaddr_in")]
type SocketAddress = [u8; ADDRESS_SIZE];

fn socket_address(address: Ipv4Addr, port: u16) -> SocketAddress {
    let mut bytes = [0; ADDRESS_SIZE];
    bytes[..2].copy_from_slice(&(AF_INET as u16).to_be_bytes());
    bytes[2..4].copy_from_slice(&port.to_le_bytes());
    bytes[4..8].copy_from_slice(&u32::from(address).to_le_bytes());
    bytes
}

/// An entry in a list of addresses. As hints, it says which ones a client wants.
#[doc(alias("addrinfo", "ares_addrinfo_node", "ares_addrinfo_hints"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AddressInfo {
    flags: u32,
    family: u32,
    socket_type: u32,
    protocol: u32,
    /// The size of the address in memory, and the address.
    address: Option<(u32, SocketAddress)>,
    canonical_name: Option<Box<[u8]>>,
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(bytes)
    }

    fn number(&mut self) -> Option<u32> {
        let bytes = self.bytes(4)?;
        Some(u32::from_be_bytes(bytes.try_into().ok()?))
    }

    /// Reads a text with a zero at its end. Without one, it only skips a byte.
    fn text(&mut self) -> Option<Box<[u8]>> {
        let len = self.0.iter().position(|&byte| byte == 0).unwrap_or(0);
        let text = &self.0[..len];
        self.0 = self.0.get(len + 1..).unwrap_or(&[]);
        (!text.is_empty()).then(|| text.into())
    }

    fn entry(&mut self) -> Option<AddressInfo> {
        let mut entry = AddressInfo {
            flags: self.number()?,
            family: self.number()?,
            socket_type: self.number()?,
            protocol: self.number()?,
            ..AddressInfo::default()
        };
        match self.number()? {
            0 if self.number()? != 0 => return None,
            0 => {}
            size if entry.family == AF_INET => {
                let mut address: SocketAddress = self.bytes(ADDRESS_SIZE)?.try_into().ok()?;
                // The family has two bytes in a message, but only one in memory.
                address[0] = 0;
                entry.address = Some((size, address));
            }
            // Before 23.0.0 the original writes over its own memory here.
            _ => return None,
        }
        entry.canonical_name = self.text();
        Some(entry)
    }
}

impl AddressInfo {
    /// Reads the list of a client with its hints, which usually has one entry.
    ///
    /// Without the magic number at the start there are no hints.
    #[doc(alias = "FromBuffer")]
    pub(crate) fn read_list(message: &[u8]) -> Option<Vec<Self>> {
        if message.len() < MIN_ENTRY_SIZE {
            return None;
        }
        let mut reader = Reader(message);
        if reader.number()? != MAGIC {
            return Some([Self::default()].into());
        }
        let mut entries = Vec::new();
        loop {
            entries.push(reader.entry()?);
            match reader.number()? {
                0 => return Some(entries),
                MAGIC => {}
                _ => return None,
            }
        }
    }

    /// Reads the hints of a request that runs in the background.
    #[doc(alias = "FromBuffer")]
    pub(crate) fn read_hints(message: &[u8]) -> Option<Self> {
        if message.len() < HINTS_SIZE {
            return None;
        }
        let mut reader = Reader(message);
        if reader.number()? != MAGIC {
            return Some(Self::default());
        }
        Some(Self {
            flags: reader.number()?,
            family: reader.number()?,
            socket_type: reader.number()?,
            protocol: reader.number()?,
            ..Self::default()
        })
    }

    /// Fills in what the client did not ask for, and the address.
    #[doc(alias = "SerializeRedirectedAddrInfo")]
    pub(crate) fn redirect(&mut self, address: Ipv4Addr, port: u16) -> Result<(), LookupError> {
        if !matches!(self.family, AF_UNSPEC | AF_INET) {
            return Err(LookupError::Family);
        }
        self.family = AF_INET;
        if self.socket_type == 0 {
            self.socket_type = SOCK_STREAM;
        }
        if self.protocol == 0 {
            self.protocol = IPPROTO_TCP;
        }
        self.address = Some((ADDRESS_SIZE as u32, socket_address(address, port)));
        Ok(())
    }

    pub(crate) fn with_name(self, name: &[u8]) -> Self {
        Self {
            canonical_name: Some(name.into()),
            ..self
        }
    }

    #[doc(alias = "ToBuffer")]
    pub(crate) fn write_list(entries: &[Self]) -> Vec<u8> {
        let mut message = Vec::new();
        for entry in entries {
            let size = entry.address.map_or(0, |(size, _)| size);
            for number in [
                MAGIC,
                entry.flags,
                entry.family,
                entry.socket_type,
                entry.protocol,
                size,
            ] {
                message.extend(number.to_be_bytes());
            }
            match &entry.address {
                Some((_, address)) => message.extend(address),
                None => message.extend([0; 4]),
            }
            message.extend(entry.canonical_name.as_deref().unwrap_or_default());
            message.push(0);
        }
        message.extend([0; 4]);
        message
    }
}

/// Returns a `hostent` with one address.
///
/// Returns `None` if there is not enough space for it, which has to be four bytes more than the
/// message.
#[doc(alias("SerializeRedirectedHostEnt", "ToBuffer"))]
pub(crate) fn host_entry(name: &[u8], address: Ipv4Addr, space: usize) -> Option<Vec<u8>> {
    const ALIAS_COUNT: u32 = 0;
    const ADDRESS_COUNT: u32 = 1;
    let message = [
        name,
        &[0],
        &ALIAS_COUNT.to_be_bytes(),
        &(AF_INET as u16).to_be_bytes(),
        &(size_of::<Ipv4Addr>() as u16).to_be_bytes(),
        &ADDRESS_COUNT.to_be_bytes(),
        &u32::from(address).to_le_bytes(),
    ]
    .concat();
    (message.len() + 4 <= space).then_some(message)
}

#[cfg(test)]
mod tests {
    use std::format;
    use std::string::String;

    use ams_crypto::sha256;

    use super::*;
    use crate::random::Random;

    const ADDRESS: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 4);
    const HOST: &[u8] = b"www.example.com";

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn lookup(hints: &[u8], port: u16) -> Option<Vec<u8>> {
        let mut entries = AddressInfo::read_list(hints)?;
        entries[0].redirect(ADDRESS, port).ok()?;
        Some(AddressInfo::write_list(&entries))
    }

    fn query(hints: &[u8], port: u16) -> Option<Vec<u8>> {
        let mut entry = AddressInfo::read_hints(hints)?;
        entry.redirect(ADDRESS, port).ok()?;
        Some(AddressInfo::write_list(&[entry.with_name(HOST)]))
    }

    /// The expected messages come from upstream's code.
    #[test]
    fn writes_answers_like_upstream() {
        let host = host_entry(HOST, ADDRESS, 36).unwrap();
        let expected = "7777772e6578616d706c652e636f6d000000000000020004000000010400007f";
        assert_eq!(hex(&host), expected);
        assert_eq!(host_entry(HOST, ADDRESS, 35), None);

        let mut entry = AddressInfo::default();
        entry.redirect(ADDRESS, 80).unwrap();
        let start = "beefcafe0000000000000002000000010000000600000010000250000400007f";
        assert_eq!(
            hex(&AddressInfo::write_list(&[entry.clone()])),
            format!("{start}00000000000000000000000000")
        );
        assert_eq!(
            hex(&AddressInfo::write_list(&[entry.with_name(HOST)])),
            format!("{start}00000000000000007777772e6578616d706c652e636f6d0000000000")
        );
    }

    fn random_hints(random: &mut Random) -> Vec<u8> {
        let mut message = Vec::new();
        let put = |message: &mut Vec<u8>, value: usize| {
            message.extend((value as u32).to_be_bytes());
        };
        for _ in 0..1 + random.next(3) {
            put(&mut message, MAGIC as usize);
            put(&mut message, random.next(4));
            put(&mut message, [0, 2, 2, 2, 28][random.next(5)]);
            put(&mut message, random.next(3));
            put(&mut message, random.next(2) * 17);
            let size = [0, 0, 16, 5][random.next(4)];
            put(&mut message, size);
            match size {
                0 => put(&mut message, 0),
                _ => message.extend((0..16).map(|_| random.next(256) as u8)),
            }
            for _ in 0..random.next(4) {
                message.push(b'a' + random.next(26) as u8);
            }
            message.push(0);
        }
        put(&mut message, 0);
        if random.next(4) == 0 {
            message.truncate(random.next(message.len() + 1));
        }
        if random.next(4) == 0 && !message.is_empty() {
            let byte = random.next(4) as u8;
            let index = random.next(message.len());
            message[index] = byte;
        }
        message
    }

    /// The hashes come from upstream's code with the same hints.
    #[test]
    fn answers_random_hints_like_upstream() {
        let mut random = Random(7);
        for (answer, size, error_count, hash) in [
            (
                lookup as fn(&[u8], u16) -> Option<Vec<u8>>,
                640_115,
                11_889,
                "438ebb9bd6ad5649f233766d9ffc4a6c6ea0eef384e648d1f57a7a322a33fff5",
            ),
            (
                query,
                905_235,
                5_335,
                "e3236766e0be8f0d434a6ca722da0b150aa3b5839304938853de4995f25fc221",
            ),
        ] {
            let mut all = Vec::new();
            let mut errors = 0;
            for _ in 0..20_000 {
                let hints = random_hints(&mut random);
                match answer(&hints, random.next(0x1_0000) as u16) {
                    Some(message) => all.extend(message),
                    None => {
                        errors += 1;
                        all.push(b'E');
                    }
                }
                all.push(1);
            }
            assert_eq!((all.len(), errors), (size, error_count));
            assert_eq!(hex(&sha256(&all)), hash);
        }
    }
}
