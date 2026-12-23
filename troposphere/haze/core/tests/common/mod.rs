// SPDX-License-Identifier: GPL-2.0-only

//! A computer on the other end of the cable, and an SD card in memory.

#![allow(dead_code)]

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write;

use ams_haze::{
    BUFFER_SIZE, DIRECTORY_READ_SIZE, DeviceProperties, EntryType, Error, FileSystem, OpenMode,
    Responder, Result, Stop, Transport,
};

pub const SD: u32 = 0xFFFF_FFFE;
pub const ROOT: u32 = 0xFFFF_FFFF;

pub const OK: u16 = 0x2001;
pub const GENERAL_ERROR: u16 = 0x2002;
pub const SESSION_NOT_OPEN: u16 = 0x2003;
pub const INVALID_OBJECT_HANDLE: u16 = 0x2009;

pub fn pattern(length: usize) -> Vec<u8> {
    (0..length).map(|i| (i * 7 + i / 251) as u8).collect()
}

fn hash(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3)
    })
}

fn hex(data: &[u8]) -> String {
    data.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

pub struct Usb {
    incoming: VecDeque<(Vec<u8>, String)>,
    pub sent: Vec<Vec<u8>>,
    /// Every transfer in order, in the form of the golden file.
    pub log: String,
    input: Vec<u8>,
    output: Vec<u8>,
    /// The cable is pulled after this many more transfers.
    pub remaining: usize,
    /// What a receive returns when the computer has nothing more to say.
    pub when_empty: Error,
}

impl Usb {
    pub fn new(capacity: usize) -> Self {
        Self {
            incoming: VecDeque::new(),
            sent: Vec::new(),
            log: String::new(),
            input: vec![0; capacity],
            output: vec![0; capacity],
            remaining: usize::MAX,
            when_empty: Error::Io,
        }
    }

    /// Queues one transfer exactly as given.
    pub fn transfer(&mut self, data: Vec<u8>, line: String) {
        self.incoming.push_back((data, line));
    }

    /// Queues a container the way a computer sends it.
    pub fn message(&mut self, data: &[u8]) {
        let capacity = self.input.len();
        for chunk in data.chunks(capacity) {
            self.transfer(chunk.to_vec(), String::new());
        }
        if data.len().is_multiple_of(capacity) {
            self.transfer(Vec::new(), String::new());
        }
    }

    pub fn pending(&self) -> usize {
        self.incoming.len()
    }

    fn pulled(&mut self) -> Result<()> {
        self.remaining = self.remaining.checked_sub(1).ok_or(Error::Io)?;
        Ok(())
    }
}

impl Transport for Usb {
    fn receive(&mut self) -> Result<usize> {
        let Some((data, line)) = self.incoming.pop_front() else {
            return Err(self.when_empty);
        };
        self.pulled()?;
        self.input[..data.len()].copy_from_slice(&data);
        let _ = writeln!(self.log, "> {line}");
        Ok(data.len())
    }

    fn received(&self) -> &[u8] {
        &self.input
    }

    fn send_buffer(&mut self) -> &mut [u8] {
        &mut self.output
    }

    fn send(&mut self, length: usize) -> Result<()> {
        self.pulled()?;
        let data = self.output[..length].to_vec();
        let _ = if length > 400 {
            writeln!(self.log, "< #{length} {:016x}", hash(&data))
        } else {
            writeln!(self.log, "< {}", hex(&data))
        };
        self.sent.push(data);
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct Node {
    /// The name in the case that it was created with.
    pub name: Vec<u8>,
    pub is_directory: bool,
    /// The start of the file. Everything after it up to the size reads as zero.
    pub data: Vec<u8>,
    pub size: u64,
    /// What was written far behind the start.
    pub far: BTreeMap<u64, Vec<u8>>,
}

/// Offsets up to here are kept in [`Node::data`].
const NEAR: u64 = 1 << 26;

impl Node {
    fn resize(&mut self, size: u64) {
        self.size = size;
        self.data.resize(size.min(NEAR) as usize, 0);
        self.far.retain(|&offset, _| offset < size);
    }
}

pub struct MemoryFs {
    /// By path in lower case, without the root.
    pub nodes: BTreeMap<Vec<u8>, Node>,
    pub capacity: u64,
    /// Fails every call with this.
    pub failure: Option<Error>,
}

impl Default for MemoryFs {
    fn default() -> Self {
        Self {
            nodes: BTreeMap::new(),
            capacity: 1 << 32,
            failure: None,
        }
    }
}

fn normalize(path: &[u8]) -> Vec<u8> {
    let parts = path
        .split(|&byte| byte == b'/')
        .filter(|part| !part.is_empty());
    parts.flat_map(|part| [b"/", part].concat()).collect()
}

fn key(path: &[u8]) -> Vec<u8> {
    normalize(path).to_ascii_lowercase()
}

fn parent(key: &[u8]) -> &[u8] {
    &key[..key.iter().rposition(|&byte| byte == b'/').unwrap_or(0)]
}

fn is_inside(path: &[u8], directory: &[u8]) -> bool {
    path.strip_prefix(directory)
        .is_some_and(|rest| rest.starts_with(b"/"))
}

pub struct Open {
    key: Vec<u8>,
    mode: OpenMode,
}

impl MemoryFs {
    fn check(&self) -> Result<()> {
        self.failure.map_or(Ok(()), Err)
    }

    fn is_directory(&self, key: &[u8]) -> bool {
        key.is_empty() || self.nodes.get(key).is_some_and(|node| node.is_directory)
    }

    pub fn node(&self, path: &str) -> Option<&Node> {
        self.nodes.get(&key(path.as_bytes()))
    }

    pub fn add(&mut self, path: &str, is_directory: bool, data: Vec<u8>) {
        self.make(path.as_bytes(), is_directory).unwrap();
        let node = self.nodes.get_mut(&key(path.as_bytes())).unwrap();
        node.size = data.len() as u64;
        node.data = data;
    }

    fn make(&mut self, path: &[u8], is_directory: bool) -> Result<()> {
        self.check()?;
        let key = key(path);
        if key.is_empty() || self.nodes.contains_key(&key) || !self.is_directory(parent(&key)) {
            return Err(Error::Fs);
        }
        let name = normalize(path);
        let name = name.rsplit(|&byte| byte == b'/').next().unwrap().to_vec();
        let node = Node {
            name,
            is_directory,
            ..Node::default()
        };
        self.nodes.insert(key, node);
        Ok(())
    }

    fn entry(&self, path: &[u8], is_directory: bool) -> Result<Vec<u8>> {
        self.check()?;
        let key = key(path);
        match self.nodes.get(&key) {
            Some(node) if node.is_directory == is_directory => Ok(key),
            _ => Err(Error::Fs),
        }
    }

    fn rename(&mut self, from: &[u8], to: &[u8], is_directory: bool) -> Result<()> {
        let source = self.entry(from, is_directory)?;
        let target = key(to);
        if (source != target && self.nodes.contains_key(&target))
            || !self.is_directory(parent(&target))
        {
            return Err(Error::Fs);
        }
        let moved: Vec<_> = self
            .nodes
            .keys()
            .filter(|&path| *path == source || is_inside(path, &source))
            .cloned()
            .collect();
        for path in moved {
            let mut node = self.nodes.remove(&path).unwrap();
            if path == source {
                node.name = normalize(to)
                    .rsplit(|&byte| byte == b'/')
                    .next()
                    .unwrap()
                    .to_vec();
            }
            self.nodes
                .insert([&target, &path[source.len()..]].concat(), node);
        }
        Ok(())
    }

    fn used(&self) -> u64 {
        self.nodes.values().map(|node| node.size).sum()
    }

    fn reserve(&self, old: u64, new: u64) -> Result<()> {
        if self.used() - old + new > self.capacity {
            Err(Error::Fs)
        } else {
            Ok(())
        }
    }

    /// The listing of the golden file.
    pub fn dump(&self) -> String {
        let mut text = String::new();
        for (path, node) in &self.nodes {
            let kind = if node.is_directory { "dir" } else { "file" };
            let _ = writeln!(
                text,
                "= {} {kind} {} {:016x}",
                String::from_utf8_lossy(path),
                node.data.len(),
                hash(&node.data)
            );
        }
        text
    }
}

pub struct Listing {
    names: Vec<Vec<u8>>,
    next: usize,
}

impl FileSystem for MemoryFs {
    type File = Open;
    type Directory = Listing;

    fn total_space(&mut self, _: &[u8]) -> Result<i64> {
        self.check()?;
        Ok(self.capacity as i64)
    }

    fn free_space(&mut self, _: &[u8]) -> Result<i64> {
        self.check()?;
        Ok((self.capacity - self.used()) as i64)
    }

    fn entry_type(&mut self, path: &[u8]) -> Result<EntryType> {
        self.check()?;
        let key = key(path);
        if self.is_directory(&key) {
            Ok(EntryType::Directory)
        } else {
            self.entry(path, false).map(|_| EntryType::File)
        }
    }

    fn create_file(&mut self, path: &[u8]) -> Result<()> {
        self.make(path, false)
    }

    fn delete_file(&mut self, path: &[u8]) -> Result<()> {
        let key = self.entry(path, false)?;
        self.nodes.remove(&key);
        Ok(())
    }

    fn rename_file(&mut self, from: &[u8], to: &[u8]) -> Result<()> {
        self.rename(from, to, false)
    }

    fn create_directory(&mut self, path: &[u8]) -> Result<()> {
        self.make(path, true)
    }

    fn delete_directory_recursively(&mut self, path: &[u8]) -> Result<()> {
        let key = self.entry(path, true)?;
        self.nodes
            .retain(|path, _| *path != key && !is_inside(path, &key));
        Ok(())
    }

    fn rename_directory(&mut self, from: &[u8], to: &[u8]) -> Result<()> {
        self.rename(from, to, true)
    }

    fn open_file(&mut self, path: &[u8], mode: OpenMode) -> Result<Open> {
        let key = self.entry(path, false)?;
        Ok(Open { key, mode })
    }

    fn file_size(&mut self, file: &mut Open) -> Result<i64> {
        self.check()?;
        Ok(self.nodes.get(&file.key).ok_or(Error::Fs)?.size as i64)
    }

    fn set_file_size(&mut self, file: &mut Open, size: i64) -> Result<()> {
        self.check()?;
        let old = self.nodes.get(&file.key).ok_or(Error::Fs)?.size;
        self.reserve(old, size as u64)?;
        self.nodes.get_mut(&file.key).unwrap().resize(size as u64);
        Ok(())
    }

    fn read_file(&mut self, file: &mut Open, offset: i64, data: &mut [u8]) -> Result<usize> {
        self.check()?;
        let node = self.nodes.get(&file.key).ok_or(Error::Fs)?;
        let offset = offset as u64;
        let rest = node.size.checked_sub(offset).ok_or(Error::Fs)?;
        let length = rest.min(data.len() as u64) as usize;
        data[..length].fill(0);
        let start = node.data.len().min(offset as usize);
        let near = (node.data.len() - start).min(length);
        data[..near].copy_from_slice(&node.data[start..start + near]);
        for (&at, bytes) in &node.far {
            for (index, &byte) in bytes.iter().enumerate() {
                if let Some(position) = (at + index as u64).checked_sub(offset)
                    && position < length as u64
                {
                    data[position as usize] = byte;
                }
            }
        }
        Ok(length)
    }

    fn write_file(&mut self, file: &mut Open, offset: i64, data: &[u8]) -> Result<()> {
        self.check()?;
        let node = self.nodes.get(&file.key).ok_or(Error::Fs)?;
        let (old, offset) = (node.size, offset as u64);
        let end = offset + data.len() as u64;
        if end > old {
            if file.mode != OpenMode::Append {
                return Err(Error::Fs);
            }
            self.reserve(old, end)?;
        }
        let node = self.nodes.get_mut(&file.key).unwrap();
        if end > old {
            node.resize(end);
        }
        if end <= NEAR {
            node.data[offset as usize..end as usize].copy_from_slice(data);
        } else {
            node.far.insert(offset, data.to_vec());
        }
        Ok(())
    }

    fn open_directory(&mut self, path: &[u8]) -> Result<Listing> {
        self.check()?;
        let directory = key(path);
        if !self.is_directory(&directory) {
            return Err(Error::Fs);
        }
        let mut names: Vec<_> = self
            .nodes
            .iter()
            .filter(|(path, _)| parent(path) == directory)
            .map(|(_, node)| node.name.clone())
            .collect();
        names.sort();
        Ok(Listing { names, next: 0 })
    }

    fn entry_count(&mut self, directory: &mut Listing) -> Result<i64> {
        self.check()?;
        Ok(directory.names.len() as i64)
    }

    fn read_directory(&mut self, directory: &mut Listing, names: &mut Vec<u8>) -> Result<usize> {
        self.check()?;
        let rest = &directory.names[directory.next..];
        let count = rest.len().min(DIRECTORY_READ_SIZE);
        for name in &rest[..count] {
            names.extend_from_slice(name);
            names.push(0);
        }
        directory.next += count;
        Ok(count)
    }
}

pub fn properties() -> DeviceProperties {
    DeviceProperties {
        firmware_version: "21.1.0".into(),
        serial_number: "XAW10000000000".into(),
    }
}

/// A string of a data set.
pub fn string(text: &str) -> Vec<u8> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.is_empty() {
        return vec![0];
    }
    let mut data = vec![units.len() as u8 + 1];
    for unit in units.iter().chain([&0]) {
        data.extend_from_slice(&unit.to_le_bytes());
    }
    data
}

pub fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

pub fn container(length: u32, kind: u16, code: u16, id: u32, payload: &[u8]) -> Vec<u8> {
    let mut data = length.to_le_bytes().to_vec();
    data.extend_from_slice(&kind.to_le_bytes());
    data.extend_from_slice(&code.to_le_bytes());
    data.extend_from_slice(&id.to_le_bytes());
    data.extend_from_slice(payload);
    data
}

pub fn object_info(name: &str, is_directory: bool, size: u32) -> Vec<u8> {
    let format: u16 = if is_directory { 0x3001 } else { 0x3000 };
    let mut data = words(&[SD]);
    data.extend_from_slice(&format.to_le_bytes());
    data.extend_from_slice(&[0, 0]);
    data.extend_from_slice(&words(&[size]));
    data.resize(52, 0);
    data.extend_from_slice(&string(name));
    data.extend_from_slice(&[0, 0, 0]);
    data
}

/// What an operation returned.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Answer {
    pub data: Vec<u8>,
    pub code: u16,
    pub parameters: Vec<u32>,
}

impl Answer {
    pub fn words(&self) -> Vec<u32> {
        self.data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&word| u32::from_le_bytes(word))
            .collect()
    }
}

pub struct Computer {
    pub device: Responder<Usb, MemoryFs>,
    pub id: u32,
}

impl Computer {
    pub fn new(fs: MemoryFs) -> Self {
        Self::with(fs, BUFFER_SIZE, 1 << 20)
    }

    pub fn with(fs: MemoryFs, capacity: usize, heap_block_size: usize) -> Self {
        let usb = Usb::new(capacity);
        Self {
            device: Responder::new(usb, fs, properties(), heap_block_size),
            id: 0,
        }
    }

    pub fn open(fs: MemoryFs) -> Self {
        let mut computer = Self::new(fs);
        assert_eq!(computer.run(0x1002, &[1]).code, OK);
        computer
    }

    pub fn usb(&mut self) -> &mut Usb {
        self.device.transport()
    }

    pub fn fs(&mut self) -> &mut MemoryFs {
        self.device.fs()
    }

    pub fn command(&mut self, code: u16, parameters: &[u32]) {
        self.id += 1;
        let payload = words(parameters);
        let length = 12 + payload.len() as u32;
        let message = container(length, 1, code, self.id, &payload);
        self.usb().message(&message);
    }

    pub fn data(&mut self, code: u16, payload: &[u8]) {
        let length = 12 + payload.len() as u32;
        let message = container(length, 2, code, self.id, payload);
        self.usb().message(&message);
    }

    /// Splits what the device sent into containers by their length.
    fn answer(&mut self) -> Answer {
        let sent: Vec<u8> = std::mem::take(&mut self.usb().sent).concat();
        let mut rest = &sent[..];
        let mut answer = Answer::default();
        while !rest.is_empty() {
            let length = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
            let (message, after) = rest.split_at(length.min(rest.len()));
            rest = after;
            let kind = u16::from_le_bytes([message[4], message[5]]);
            if kind == 2 {
                answer.data = message[12..].to_vec();
            } else {
                assert_eq!(kind, 3);
                answer.code = u16::from_le_bytes([message[6], message[7]]);
                answer.parameters = message[12..]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&word| u32::from_le_bytes(word))
                    .collect();
            }
        }
        answer
    }

    /// Serves the queued request.
    pub fn serve(&mut self) -> Result<Answer> {
        let result = self.device.handle_request();
        let answer = self.answer();
        result.map(|()| answer)
    }

    pub fn run(&mut self, code: u16, parameters: &[u32]) -> Answer {
        self.command(code, parameters);
        self.serve().unwrap()
    }

    pub fn run_with_data(&mut self, code: u16, parameters: &[u32], data: &[u8]) -> Answer {
        self.command(code, parameters);
        self.data(code, data);
        self.serve().unwrap()
    }

    pub fn list(&mut self, parent: u32) -> Vec<u32> {
        let answer = self.run(0x1007, &[SD, 0, parent]);
        assert_eq!(answer.code, OK);
        answer.words()[1..].to_vec()
    }

    pub fn create(&mut self, parent: u32, name: &str, data: Option<&[u8]>) -> u32 {
        let info = object_info(
            name,
            data.is_none(),
            data.map_or(0, |data| data.len() as u32),
        );
        let answer = self.run_with_data(0x100C, &[SD, parent], &info);
        assert_eq!(answer.code, OK, "{name}");
        if let Some(data) = data {
            assert_eq!(self.run_with_data(0x100D, &[], data).code, OK);
        }
        answer.parameters[2]
    }

    pub fn stop(&mut self, stop: Stop) -> Stop {
        self.usb().when_empty = Error::Stop(stop);
        self.device.run()
    }
}
