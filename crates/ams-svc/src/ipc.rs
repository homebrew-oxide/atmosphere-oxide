// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The parts of an IPC message that the kernel processes.
//!
//! A message consists of 32-bit words: the [`MessageHeader`], the
//! [`SpecialHeader`] with the process ID and handles, pointer descriptors, map
//! alias descriptors, raw data and the receive list.

use core::sync::atomic::{AtomicU32, Ordering};

use ams_results::{Error, Result};
use ams_util::bit_pack;

use crate::Handle;
use crate::types::open_enums;

bit_pack! {
    #[derive(PartialEq, Eq)]
    struct HeaderWord0(u32) {
        tag / with_tag: 0, 16 => u16;
        pointer_count / with_pointer_count: 16, 4 => usize;
        send_count / with_send_count: 20, 4 => usize;
        receive_count / with_receive_count: 24, 4 => usize;
        exchange_count / with_exchange_count: 28, 4 => usize;
    }
}

bit_pack! {
    #[derive(PartialEq, Eq)]
    struct HeaderWord1(u32) {
        raw_count / with_raw_count: 0, 10 => usize;
        receive_list_count / with_receive_list_count: 10, 4 => u32;
        receive_list_offset / with_receive_list_offset: 20, 11 => usize;
        has_special_header / with_has_special_header: 31, 1 => bool;
    }
}

open_enums! {
    /// How a message receives data through pointer descriptors. Larger values
    /// are a number of receive list entries plus
    /// [`COUNT_OFFSET`](Self::COUNT_OFFSET).
    pub struct ReceiveListCountType(u32) {
        NONE = 0,
        TO_MESSAGE_BUFFER = 1,
        TO_SINGLE_BUFFER = 2,
    }
}

impl ReceiveListCountType {
    pub const COUNT_OFFSET: u32 = 2;
    pub const COUNT_MAX: u32 = 13;

    /// Returns the number of entries in the receive list.
    pub const fn entries(self) -> usize {
        match self {
            Self::NONE | Self::TO_MESSAGE_BUFFER => 0,
            Self::TO_SINGLE_BUFFER => 1,
            Self(count) => (count - Self::COUNT_OFFSET) as usize,
        }
    }
}

/// A part of a message with a fixed number of words.
pub trait Descriptor: Copy {
    /// The size in words.
    const WORDS: usize;
    type Words: AsRef<[u32]> + AsMut<[u32]> + Default;

    fn from_words(words: Self::Words) -> Self;
    fn into_words(self) -> Self::Words;
}

macro_rules! impl_descriptor {
    ($type:ty, $words:literal, $value:ident => $into:expr, $from:expr) => {
        impl Descriptor for $type {
            const WORDS: usize = $words;
            type Words = [u32; $words];

            fn from_words(words: Self::Words) -> Self {
                $from(words)
            }

            fn into_words(self) -> Self::Words {
                let $value = self;
                $into
            }
        }
    };
}

/// The first two words of a message. The default is a message that is empty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MessageHeader {
    first: HeaderWord0,
    second: HeaderWord1,
}

/// The number of items in a message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MessageCounts {
    pub pointers: usize,
    pub sends: usize,
    pub receives: usize,
    pub exchanges: usize,
    /// The size of the raw data in words.
    pub raw: usize,
    pub receive_list: ReceiveListCountType,
}

impl MessageHeader {
    pub const fn new(tag: u16, has_special_header: bool, counts: MessageCounts) -> Self {
        Self {
            first: HeaderWord0::new()
                .with_tag(tag)
                .with_pointer_count(counts.pointers)
                .with_send_count(counts.sends)
                .with_receive_count(counts.receives)
                .with_exchange_count(counts.exchanges),
            second: HeaderWord1::new()
                .with_raw_count(counts.raw)
                .with_receive_list_count(counts.receive_list.0)
                .with_has_special_header(has_special_header),
        }
    }

    pub const fn tag(self) -> u16 {
        self.first.tag()
    }

    pub const fn pointer_count(self) -> usize {
        self.first.pointer_count()
    }

    pub const fn send_count(self) -> usize {
        self.first.send_count()
    }

    pub const fn receive_count(self) -> usize {
        self.first.receive_count()
    }

    pub const fn exchange_count(self) -> usize {
        self.first.exchange_count()
    }

    pub const fn map_alias_count(self) -> usize {
        self.send_count() + self.receive_count() + self.exchange_count()
    }

    pub const fn raw_count(self) -> usize {
        self.second.raw_count()
    }

    pub const fn receive_list_count(self) -> ReceiveListCountType {
        ReceiveListCountType(self.second.receive_list_count())
    }

    #[must_use]
    pub const fn with_receive_list_count(self, count: ReceiveListCountType) -> Self {
        Self {
            second: self.second.with_receive_list_count(count.0),
            ..self
        }
    }

    /// Returns the index of the receive list, or zero if it follows the raw
    /// data.
    pub const fn receive_list_offset(self) -> usize {
        self.second.receive_list_offset()
    }

    pub const fn has_special_header(self) -> bool {
        self.second.has_special_header()
    }
}

impl_descriptor!(
    MessageHeader, 2,
    header => [header.first.bits(), header.second.bits()],
    |[first, second]: [u32; 2]| Self {
        first: HeaderWord0::from_bits(first),
        second: HeaderWord1::from_bits(second),
    }
);

bit_pack! {
    /// The word that announces the process ID and handles.
    #[derive(PartialEq, Eq)]
    struct SpecialWord(u32) {
        has_process_id / with_has_process_id: 0, 1 => bool;
        copy_handle_count / with_copy_handle_count: 1, 4 => usize;
        move_handle_count / with_move_handle_count: 5, 4 => usize;
    }
}

/// The process ID and the handles in a message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpecialHeader(Option<SpecialWord>);

impl SpecialHeader {
    /// A message without a process ID or handles does not need the header.
    pub const NONE: Self = Self(None);

    pub const fn new(process_id: bool, copy_handles: usize, move_handles: usize) -> Self {
        Self(Some(
            SpecialWord::new()
                .with_has_process_id(process_id)
                .with_copy_handle_count(copy_handles)
                .with_move_handle_count(move_handles),
        ))
    }

    const fn word(self) -> SpecialWord {
        match self.0 {
            Some(word) => word,
            None => SpecialWord::new(),
        }
    }

    pub const fn has_process_id(self) -> bool {
        self.word().has_process_id()
    }

    pub const fn copy_handle_count(self) -> usize {
        self.word().copy_handle_count()
    }

    pub const fn move_handle_count(self) -> usize {
        self.word().move_handle_count()
    }

    /// Returns the size of the header itself in words.
    #[doc(alias = "GetHeaderSize")]
    pub const fn header_words(self) -> usize {
        self.0.is_some() as usize
    }

    /// Returns the size of the process ID and the handles in words.
    #[doc(alias = "GetDataSize")]
    pub const fn data_words(self) -> usize {
        self.has_process_id() as usize * 2 + self.copy_handle_count() + self.move_handle_count()
    }
}

open_enums! {
    /// Which memory the receiver of a map alias descriptor accepts.
    pub struct MapAliasAttribute(u8) {
        IPC = 0,
        NON_SECURE_IPC = 1,
        NON_DEVICE_IPC = 3,
    }
}

bit_pack! {
    #[derive(PartialEq, Eq)]
    struct MapAliasWord(u32) {
        attribute / with_attribute: 0, 2 => u8;
        address_high / with_address_high: 2, 3 => u32;
        size_high / with_size_high: 24, 4 => u32;
        address_mid / with_address_mid: 28, 4 => u32;
    }
}

/// Memory of the sender that is mapped into the receiver.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MapAliasDescriptor {
    size_low: u32,
    address_low: u32,
    word: MapAliasWord,
}

/// Puts the parts of an address with 39 bits together.
const fn join_address(low: u32, mid: u32, high: u32) -> u64 {
    ((high << 4 | mid) as u64) << 32 | low as u64
}

impl MapAliasDescriptor {
    /// Bits of the address above 39 and of the size above 36 are lost.
    pub const fn new(address: u64, size: u64, attribute: MapAliasAttribute) -> Self {
        Self {
            size_low: size as u32,
            address_low: address as u32,
            word: MapAliasWord::new()
                .with_attribute(attribute.0)
                .with_address_mid((address >> 32) as u32)
                .with_size_high((size >> 32) as u32)
                .with_address_high((address >> 36) as u32),
        }
    }

    pub const fn address(self) -> u64 {
        join_address(
            self.address_low,
            self.word.address_mid(),
            self.word.address_high(),
        )
    }

    pub const fn size(self) -> u64 {
        (self.word.size_high() as u64) << 32 | self.size_low as u64
    }

    pub const fn attribute(self) -> MapAliasAttribute {
        MapAliasAttribute(self.word.attribute())
    }
}

impl_descriptor!(
    MapAliasDescriptor, 3,
    descriptor => [descriptor.size_low, descriptor.address_low, descriptor.word.bits()],
    |[size_low, address_low, word]: [u32; 3]| Self {
        size_low,
        address_low,
        word: MapAliasWord::from_bits(word),
    }
);

bit_pack! {
    #[derive(PartialEq, Eq)]
    struct PointerWord(u32) {
        index / with_index: 0, 4 => usize;
        address_high / with_address_high: 6, 3 => u32;
        address_mid / with_address_mid: 12, 4 => u32;
        size / with_size: 16, 16 => usize;
    }
}

/// Memory of the sender that is copied to an entry of the receive list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerDescriptor {
    word: PointerWord,
    address_low: u32,
}

impl PointerDescriptor {
    /// Bits of the address above 39 and of the size above 16 are lost.
    pub const fn new(address: u64, size: usize, index: usize) -> Self {
        Self {
            word: PointerWord::new()
                .with_index(index)
                .with_address_high((address >> 36) as u32)
                .with_address_mid((address >> 32) as u32)
                .with_size(size),
            address_low: address as u32,
        }
    }

    pub const fn index(self) -> usize {
        self.word.index()
    }

    pub const fn address(self) -> u64 {
        join_address(
            self.address_low,
            self.word.address_mid(),
            self.word.address_high(),
        )
    }

    pub const fn size(self) -> usize {
        self.word.size()
    }
}

impl_descriptor!(
    PointerDescriptor, 2,
    descriptor => [descriptor.word.bits(), descriptor.address_low],
    |[word, address_low]: [u32; 2]| Self {
        word: PointerWord::from_bits(word),
        address_low,
    }
);

bit_pack! {
    #[derive(PartialEq, Eq)]
    struct ReceiveListWord(u32) {
        address_high / with_address_high: 0, 7 => u32;
        size / with_size: 16, 16 => usize;
    }
}

/// Memory of the receiver for the data of pointer descriptors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReceiveListEntry {
    address_low: u32,
    word: ReceiveListWord,
}

impl ReceiveListEntry {
    /// Bits of the address above 39 and of the size above 16 are lost.
    pub const fn new(address: u64, size: usize) -> Self {
        Self {
            address_low: address as u32,
            word: ReceiveListWord::new()
                .with_address_high((address >> 32) as u32)
                .with_size(size),
        }
    }

    pub const fn address(self) -> u64 {
        (self.word.address_high() as u64) << 32 | self.address_low as u64
    }

    pub const fn size(self) -> usize {
        self.word.size()
    }
}

impl_descriptor!(
    ReceiveListEntry, 2,
    entry => [entry.address_low, entry.word.bits()],
    |[address_low, word]: [u32; 2]| Self {
        address_low,
        word: ReceiveListWord::from_bits(word),
    }
);

/// Where the parts of a message are, as indices of words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageLayout {
    header: MessageHeader,
    special: SpecialHeader,
}

impl MessageLayout {
    pub const fn new(header: MessageHeader, special: SpecialHeader) -> Self {
        Self { header, special }
    }

    /// Returns the index of the process ID and the handles.
    #[doc(alias = "GetSpecialDataIndex")]
    pub const fn special_data(self) -> usize {
        MessageHeader::WORDS + self.special.header_words()
    }

    #[doc(alias = "GetPointerDescriptorIndex")]
    pub const fn pointer_descriptors(self) -> usize {
        self.special_data() + self.special.data_words()
    }

    #[doc(alias = "GetMapAliasDescriptorIndex")]
    pub const fn map_alias_descriptors(self) -> usize {
        self.pointer_descriptors() + self.header.pointer_count() * PointerDescriptor::WORDS
    }

    #[doc(alias = "GetRawDataIndex")]
    pub const fn raw_data(self) -> usize {
        self.map_alias_descriptors() + self.header.map_alias_count() * MapAliasDescriptor::WORDS
    }

    #[doc(alias = "GetReceiveListIndex")]
    pub const fn receive_list(self) -> usize {
        match self.header.receive_list_offset() {
            0 => self.raw_data() + self.header.raw_count(),
            offset => offset,
        }
    }

    /// Returns the size of the message in words.
    #[doc(alias = "GetMessageBufferSize")]
    pub const fn words(self) -> usize {
        self.receive_list() + self.header.receive_list_count().entries() * ReceiveListEntry::WORDS
    }
}

/// A buffer with a message.
///
/// Other threads can change a buffer in user memory at any time, so every
/// access is an atomic one. Read a value once and check that copy.
///
/// Methods with an index panic if it is out of bounds. The setters return the
/// index of the word after the written ones.
#[derive(Clone, Copy, Debug)]
pub struct MessageBuffer<'a> {
    words: &'a [AtomicU32],
}

impl<'a> MessageBuffer<'a> {
    pub const fn new(words: &'a [AtomicU32]) -> Self {
        Self { words }
    }

    /// Returns the words of the buffer.
    #[doc(alias = "GetBufferForDebug")]
    pub const fn words(self) -> &'a [AtomicU32] {
        self.words
    }

    #[doc(alias = "Get32")]
    pub fn get_u32(self, index: usize) -> u32 {
        self.words[index].load(Ordering::Relaxed)
    }

    #[doc(alias = "Set")]
    pub fn set_u32(self, index: usize, value: u32) -> usize {
        self.words[index].store(value, Ordering::Relaxed);
        index + 1
    }

    #[doc(alias = "Get64")]
    #[doc(alias = "GetProcessId")]
    pub fn get_u64(self, index: usize) -> u64 {
        u64::from(self.get_u32(index)) | u64::from(self.get_u32(index + 1)) << 32
    }

    #[doc(alias = "SetProcessId")]
    pub fn set_u64(self, index: usize, value: u64) -> usize {
        self.set_u32(index, value as u32);
        self.set_u32(index + 1, (value >> 32) as u32)
    }

    pub fn handle(self, index: usize) -> Handle {
        Handle(self.get_u32(index))
    }

    pub fn set_handle(self, index: usize, handle: Handle) -> usize {
        self.set_u32(index, handle.0)
    }

    pub fn header(self) -> MessageHeader {
        self.get(0)
    }

    pub fn set_header(self, header: MessageHeader) -> usize {
        self.set(0, header)
    }

    /// Reads the special header if `header` says that there is one.
    pub fn special_header(self, header: MessageHeader) -> SpecialHeader {
        SpecialHeader(
            header
                .has_special_header()
                .then(|| SpecialWord::from_bits(self.get_u32(MessageHeader::WORDS))),
        )
    }

    pub fn set_special_header(self, special: SpecialHeader) -> usize {
        match special.0 {
            Some(word) => self.set_u32(MessageHeader::WORDS, word.bits()),
            None => MessageHeader::WORDS,
        }
    }

    /// Reads a descriptor or an entry of the receive list.
    pub fn get<T: Descriptor>(self, index: usize) -> T {
        let mut words = T::Words::default();
        self.read(index, words.as_mut());
        T::from_words(words)
    }

    #[doc(alias = "Set")]
    pub fn set<T: Descriptor>(self, index: usize, descriptor: T) -> usize {
        self.write(index, descriptor.into_words().as_ref())
    }

    /// Copies words out of the message.
    #[doc(alias = "GetRawArray")]
    pub fn read(self, index: usize, words: &mut [u32]) {
        let source = &self.words[index..][..words.len()];
        for (word, source) in words.iter_mut().zip(source) {
            *word = source.load(Ordering::Relaxed);
        }
    }

    /// Copies words into the message.
    #[doc(alias = "SetRawArray")]
    pub fn write(self, index: usize, words: &[u32]) -> usize {
        for (target, &word) in self.words[index..][..words.len()].iter().zip(words) {
            target.store(word, Ordering::Relaxed);
        }
        index + words.len()
    }

    /// Makes the message an empty one.
    #[doc(alias = "SetNull")]
    pub fn clear(self) {
        self.set_header(MessageHeader::default());
    }

    /// Returns the result of a request that was sent without waiting.
    #[doc(alias = "GetAsyncResult")]
    pub fn async_result(self) -> Result {
        if self.header() != MessageHeader::default() {
            return Ok(());
        }
        Error::check(self.get_u32(MessageHeader::WORDS))
    }

    /// Replaces the message with the result of a request that was sent without
    /// waiting.
    pub fn set_async_result(self, result: Result) {
        let index = self.set_header(MessageHeader::default());
        self.set_u32(index, Error::raw_result(result));
    }
}
