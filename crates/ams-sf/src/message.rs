// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Messages with sizes that are safe to use.

use ams_results::{Result, sf};
use ams_svc::Handle;
use ams_svc::ipc::{
    Descriptor, MapAliasDescriptor, MessageBuffer, MessageCounts, MessageHeader, MessageLayout,
    PointerDescriptor, ReceiveListEntry, SpecialHeader,
};
use ams_svc_user::OwnedHandle;

use crate::argument::RawData;
use crate::layout::MESSAGE_WORDS;

/// The size of a message in bytes.
pub const MESSAGE_SIZE: usize = MESSAGE_WORDS * 4;

/// A message whose parts are all in the buffer.
#[derive(Clone, Copy, Debug)]
pub struct Message<'a> {
    pub buffer: MessageBuffer<'a>,
    pub header: MessageHeader,
    pub special: SpecialHeader,
    pub layout: MessageLayout,
}

impl<'a> Message<'a> {
    /// Reads the headers. Only the handles are sure to be in the buffer.
    pub fn read(buffer: MessageBuffer<'a>) -> Self {
        let header = buffer.header();
        let special = buffer.special_header(header);
        Self {
            buffer,
            header,
            special,
            layout: MessageLayout::new(header, special),
        }
    }

    /// Reads the headers of a message from the kernel and checks the size.
    ///
    /// The handles in a message of the wrong size close. Otherwise the caller has to take them.
    ///
    /// # Safety
    ///
    /// See [`Self::take_handles`].
    #[allow(unsafe_code)]
    pub unsafe fn from_kernel(buffer: MessageBuffer<'a>) -> Result<Self> {
        let message = Self::read(buffer);
        let Self { header, layout, .. } = message;
        // The receive list can be anywhere for the kernel. Upstream expects it after the raw data.
        let receive_list_words =
            header.receive_list_count().entries() * <ReceiveListEntry as Descriptor>::WORDS;
        if layout.raw_data() + header.raw_count() + receive_list_words > buffer.words().len() {
            // SAFETY: The caller upholds the contract.
            unsafe { message.take_handles() }.for_each(drop);
            return Err(sf::hipc::INVALID_REQUEST_SIZE);
        }
        Ok(message)
    }

    /// Returns the headers of a message.
    pub const fn headers(
        tag: u16,
        counts: MessageCounts,
        special: SpecialHeader,
    ) -> (MessageHeader, SpecialHeader) {
        let has_special = special.header_words() != 0;
        (MessageHeader::new(tag, has_special, counts), special)
    }

    /// Writes the headers of a new message.
    ///
    /// # Panics
    ///
    /// Panics if the message does not fit.
    pub fn build(
        buffer: MessageBuffer<'a>,
        tag: u16,
        counts: MessageCounts,
        special: SpecialHeader,
    ) -> Self {
        let (header, special) = Self::headers(tag, counts, special);
        let layout = MessageLayout::new(header, special);
        assert!(layout.words() <= buffer.words().len());
        buffer.set_header(header);
        buffer.set_special_header(special);
        Self {
            buffer,
            header,
            special,
            layout,
        }
    }

    pub fn process_id(self) -> Option<u64> {
        self.special
            .has_process_id()
            .then(|| self.buffer.get_u64(self.layout.special_data()))
    }

    fn handles(self) -> usize {
        self.layout.special_data() + usize::from(self.special.has_process_id()) * 2
    }

    /// Returns the index of a copied handle.
    pub fn copy_handle(self, index: usize) -> usize {
        debug_assert!(index < self.special.copy_handle_count());
        self.handles() + index
    }

    /// Returns the index of a moved handle.
    pub fn move_handle(self, index: usize) -> usize {
        debug_assert!(index < self.special.move_handle_count());
        self.handles() + self.special.copy_handle_count() + index
    }

    /// Returns the index of a pointer descriptor.
    pub fn pointer(self, index: usize) -> usize {
        debug_assert!(index < self.header.pointer_count());
        self.layout.pointer_descriptors() + index * PointerDescriptor::WORDS
    }

    /// Returns the index of a descriptor for memory that the server reads.
    pub fn send(self, index: usize) -> usize {
        debug_assert!(index < self.header.send_count());
        self.layout.map_alias_descriptors() + index * MapAliasDescriptor::WORDS
    }

    /// Returns the index of a descriptor for memory that the server writes.
    pub fn receive(self, index: usize) -> usize {
        debug_assert!(index < self.header.receive_count());
        let index = self.header.send_count() + index;
        self.layout.map_alias_descriptors() + index * MapAliasDescriptor::WORDS
    }

    /// Takes the handles out of the message, first the copied ones and then the moved ones.
    ///
    /// They are invalid in the message afterwards, because a deferred request is read again.
    ///
    /// # Safety
    ///
    /// The kernel must have put the handles into the message, and nothing else may own them.
    #[allow(unsafe_code)]
    pub unsafe fn take_handles(self) -> impl Iterator<Item = Option<OwnedHandle>> {
        let count = self.special.copy_handle_count() + self.special.move_handle_count();
        // SAFETY: The caller upholds the contract.
        unsafe { self.take_first_handles(count) }
    }

    /// Takes only the copied handles out of the message.
    ///
    /// # Safety
    ///
    /// See [`Self::take_handles`].
    #[allow(unsafe_code)]
    pub unsafe fn take_copy_handles(self) -> impl Iterator<Item = Option<OwnedHandle>> {
        // SAFETY: The caller upholds the contract.
        unsafe { self.take_first_handles(self.special.copy_handle_count()) }
    }

    /// # Safety
    ///
    /// See [`Self::take_handles`]. There must be `count` handles.
    #[allow(unsafe_code)]
    unsafe fn take_first_handles(self, count: usize) -> impl Iterator<Item = Option<OwnedHandle>> {
        (0..count).map(move |index| {
            let index = self.handles() + index;
            let handle = self.buffer.handle(index);
            self.buffer.set_handle(index, Handle::INVALID);
            // SAFETY: This process received the handle, and it is not in the message any more.
            (handle != Handle::INVALID).then(|| unsafe { OwnedHandle::from_raw(handle) })
        })
    }

    /// Copies bytes out of the message. Bytes after the end of the message are zero.
    pub fn read_bytes(self, offset: usize, target: &mut [u8]) {
        for (index, byte) in target.iter_mut().enumerate() {
            let position = offset + index;
            *byte = match position / 4 {
                word if word < self.buffer.words().len() => {
                    self.buffer.get_u32(word).to_le_bytes()[position % 4]
                }
                _ => 0,
            };
        }
    }

    /// Copies whole words out of the message. Bytes after the end of the message are zero.
    pub fn read_raw(self, word: usize, size: usize) -> RawData {
        let mut data = RawData::ZERO;
        let words = self.buffer.words().get(word..).unwrap_or(&[]);
        let (chunks, _) = data.0[..size.next_multiple_of(4)].as_chunks_mut::<4>();
        for (index, chunk) in chunks.iter_mut().enumerate().take(words.len()) {
            *chunk = self.buffer.get_u32(word + index).to_le_bytes();
        }
        data
    }

    /// Writes a number that can start in the middle of a word.
    pub fn write_u16(self, offset: usize, value: u16) {
        let shift = offset % 4 * 8;
        let word = self.buffer.get_u32(offset / 4) & !(u32::from(u16::MAX) << shift);
        self.buffer
            .set_u32(offset / 4, word | u32::from(value) << shift);
    }

    /// Copies whole words into the message.
    pub fn write_raw(self, word: usize, data: &RawData, size: usize) {
        let (chunks, _) = data.0[..size.next_multiple_of(4)].as_chunks::<4>();
        for (index, &chunk) in chunks.iter().enumerate() {
            self.buffer.set_u32(word + index, u32::from_le_bytes(chunk));
        }
    }
}
