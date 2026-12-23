// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Where the arguments and the results of a command are in its messages.
//!
//! All of this happens at compile time, so a command that does not fit a message is an error there.

use ams_svc::ipc::{MapAliasAttribute, MessageCounts, ReceiveListCountType, SpecialHeader};

/// The size of the message buffer in thread-local storage in words.
pub const MESSAGE_WORDS: usize = 0x40;

pub const MAX_ARGUMENTS: usize = 16;
pub const MAX_OUTPUTS: usize = 12;
pub const MAX_BUFFERS: usize = 8;
/// The most handles that a command takes, and the most handles and objects that it returns.
pub const MAX_HANDLES: usize = 8;
pub const MAX_OBJECTS: usize = 8;

/// How a buffer gets to the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    MapAlias,
    Pointer,
    AutoSelect,
}

#[derive(Clone, Copy, Debug)]
pub struct BufferKind {
    pub is_output: bool,
    pub method: Method,
    pub attribute: MapAliasAttribute,
    /// The size of the structure in the buffer, or zero if the client chooses the size.
    pub fixed_size: usize,
}

impl BufferKind {
    pub const fn uses_map_alias(self) -> bool {
        !matches!(self.method, Method::Pointer)
    }

    pub const fn uses_pointer(self) -> bool {
        !matches!(self.method, Method::MapAlias)
    }
}

/// What a parameter of a command is.
#[derive(Clone, Copy, Debug)]
pub enum ArgumentKind {
    Value { size: usize, align: usize },
    ProcessId,
    AppletResourceUserId,
    Buffer(BufferKind),
    CopyHandle,
    Object,
}

/// What a result of a command is.
#[derive(Clone, Copy, Debug)]
pub enum OutputKind {
    Value { size: usize, align: usize },
    CopyHandle,
    MoveHandle,
    Object,
}

/// The location of one argument or result: the offset of a value in the raw data, or the index of
/// anything else among its kind.
pub type Place = u8;

/// The number of descriptors and handles that a request of a command has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RequestCounts {
    pub in_pointers: usize,
    pub out_pointers: usize,
    /// Output pointer buffers whose size is in the request.
    pub sized_out_pointers: usize,
    pub in_map_aliases: usize,
    pub out_map_aliases: usize,
    pub copy_handles: usize,
    pub objects: usize,
}

/// The number of handles and objects that a reply of a command has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplyCounts {
    pub copy_handles: usize,
    pub move_handles: usize,
    pub objects: usize,
}

/// The messages of a command.
#[derive(Debug)]
pub struct Layout {
    arguments: [Place; MAX_ARGUMENTS],
    outputs: [Place; MAX_OUTPUTS],
    buffers: [BufferKind; MAX_BUFFERS],
    buffer_count: usize,
    pub(crate) takes_process_id: bool,
    /// The size of the values in the request in bytes, without the padding after the last one.
    pub(crate) exact_input_size: usize,
    /// The size of the values in the request in bytes.
    pub(crate) input_size: usize,
    /// The size of the values in the reply in bytes, which is a multiple of a word.
    pub(crate) output_size: usize,
    pub(crate) request: RequestCounts,
    pub(crate) reply: ReplyCounts,
}

/// The size and the alignment of a value, or `None` for anything outside of the raw data.
type RawArgument = Option<(usize, usize)>;

/// Gives every value an offset and returns the size of all of them.
///
/// The values are in the order of their alignment if `is_sorted`, and in their own order otherwise.
const fn place_values<const N: usize>(
    values: &[RawArgument; N],
    is_sorted: bool,
    places: &mut [Place; N],
) -> usize {
    let mut offset = 0;
    // Alignments go up to 16. One round takes everything if the order stays.
    let mut round = if is_sorted { 1 } else { 16 };
    while round <= 16 {
        let mut index = 0;
        while index < N {
            if let Some((size, align)) = values[index]
                && (align == round || !is_sorted)
            {
                offset = usize::next_multiple_of(offset, align);
                assert!(
                    offset + size <= MESSAGE_WORDS * 4,
                    "the values do not fit a message"
                );
                places[index] = offset as Place;
                offset += size;
            }
            index += 1;
        }
        round *= 2;
    }
    offset
}

const fn take_index(count: &mut usize) -> Place {
    let index = *count;
    *count += 1;
    index as Place
}

impl Layout {
    /// Returns the layout for CMIF, which sorts values by alignment.
    pub const fn cmif(arguments: &[ArgumentKind], outputs: &[OutputKind]) -> Self {
        let layout = Self::new(arguments, outputs, true, 2);
        // The headers of a domain, the padding and the data must fit in any case.
        const DOMAIN_HEADERS: usize = 0x30;
        assert!(
            layout.reply_words(DOMAIN_HEADERS) <= MESSAGE_WORDS,
            "the reply does not fit a message"
        );
        assert!(
            layout.request_words(DOMAIN_HEADERS) <= MESSAGE_WORDS,
            "the request does not fit a message"
        );
        layout
    }

    /// Returns the layout for TIPC, which keeps the order of the values.
    pub const fn tipc(arguments: &[ArgumentKind], outputs: &[OutputKind]) -> Self {
        let layout = Self::new(arguments, outputs, false, 4);
        let mut index = 0;
        while index < arguments.len() {
            assert!(
                !matches!(arguments[index], ArgumentKind::Value { .. })
                    || layout.arguments[index].is_multiple_of(4),
                "TIPC has every argument at the start of a word"
            );
            index += 1;
        }
        let mut index = 0;
        while index < layout.buffer_count {
            assert!(
                matches!(layout.buffers[index].method, Method::MapAlias)
                    && layout.buffers[index].fixed_size == 0,
                "TIPC only has buffers that the kernel maps"
            );
            index += 1;
        }
        assert!(
            layout.request.objects == 0 && layout.reply.objects == 0,
            "TIPC has no objects"
        );
        assert!(
            layout.request_words(0) <= MESSAGE_WORDS && layout.reply_words(4) <= MESSAGE_WORDS,
            "the command does not fit a message"
        );
        layout
    }

    const fn new(
        arguments: &[ArgumentKind],
        outputs: &[OutputKind],
        is_cmif: bool,
        input_align: usize,
    ) -> Self {
        assert!(arguments.len() <= MAX_ARGUMENTS, "too many arguments");
        assert!(outputs.len() <= MAX_OUTPUTS, "too many results");
        let mut layout = Self {
            arguments: [0; MAX_ARGUMENTS],
            outputs: [0; MAX_OUTPUTS],
            buffers: [BufferKind {
                is_output: false,
                method: Method::MapAlias,
                attribute: MapAliasAttribute::IPC,
                fixed_size: 0,
            }; MAX_BUFFERS],
            buffer_count: 0,
            takes_process_id: false,
            exact_input_size: 0,
            input_size: 0,
            output_size: 0,
            request: RequestCounts {
                in_pointers: 0,
                out_pointers: 0,
                sized_out_pointers: 0,
                in_map_aliases: 0,
                out_map_aliases: 0,
                copy_handles: 0,
                objects: 0,
            },
            reply: ReplyCounts {
                copy_handles: 0,
                move_handles: 0,
                objects: 0,
            },
        };

        let mut values = [None; MAX_ARGUMENTS];
        let mut index = 0;
        while index < arguments.len() {
            match arguments[index] {
                ArgumentKind::Value { size, align } => values[index] = Some((size, align)),
                ArgumentKind::ProcessId => {
                    layout.takes_process_id = true;
                    // CMIF has a place for it, although the kernel writes it to the header.
                    if is_cmif {
                        values[index] = Some((8, 8));
                    }
                }
                ArgumentKind::AppletResourceUserId => {
                    assert!(is_cmif, "TIPC has no applet resource user IDs");
                    layout.takes_process_id = true;
                    values[index] = Some((8, 8));
                }
                ArgumentKind::Buffer(kind) => {
                    assert!(layout.buffer_count < MAX_BUFFERS, "too many buffers");
                    layout.buffers[layout.buffer_count] = kind;
                    layout.arguments[index] = take_index(&mut layout.buffer_count);
                    layout.count_buffer(kind);
                }
                ArgumentKind::CopyHandle => {
                    layout.arguments[index] = take_index(&mut layout.request.copy_handles);
                }
                ArgumentKind::Object => {
                    layout.arguments[index] = take_index(&mut layout.request.objects);
                }
            }
            index += 1;
        }
        layout.exact_input_size = place_values(&values, is_cmif, &mut layout.arguments);
        layout.input_size = usize::next_multiple_of(layout.exact_input_size, input_align);

        let mut values = [None; MAX_OUTPUTS];
        let mut index = 0;
        while index < outputs.len() {
            match outputs[index] {
                OutputKind::Value { size, align } => values[index] = Some((size, align)),
                OutputKind::CopyHandle => {
                    layout.outputs[index] = take_index(&mut layout.reply.copy_handles);
                }
                OutputKind::MoveHandle => {
                    layout.outputs[index] = take_index(&mut layout.reply.move_handles);
                }
                OutputKind::Object => {
                    layout.outputs[index] = take_index(&mut layout.reply.objects);
                }
            }
            index += 1;
        }
        let output_size = place_values(&values, is_cmif, &mut layout.outputs);
        layout.output_size = usize::next_multiple_of(output_size, 4);

        assert!(
            layout.request.copy_handles <= MAX_HANDLES,
            "too many handles"
        );
        assert!(layout.request.objects <= MAX_OBJECTS, "too many objects");
        assert!(
            layout.reply.copy_handles + layout.reply.move_handles + layout.reply.objects
                <= MAX_HANDLES,
            "too many handles and objects in the reply"
        );
        layout
    }

    const fn count_buffer(&mut self, kind: BufferKind) {
        let counts = &mut self.request;
        if kind.uses_map_alias() {
            if kind.is_output {
                counts.out_map_aliases += 1;
            } else {
                counts.in_map_aliases += 1;
            }
        }
        if kind.uses_pointer() {
            if kind.is_output {
                counts.out_pointers += 1;
                counts.sized_out_pointers += (kind.fixed_size == 0) as usize;
            } else {
                counts.in_pointers += 1;
            }
        }
    }

    /// Returns the size of a request in words, including `headers` bytes in the raw data.
    const fn request_words(&self, headers: usize) -> usize {
        let counts = &self.request;
        let special = 1 + 2 + counts.copy_handles;
        let descriptors =
            2 * counts.in_pointers + 3 * (counts.in_map_aliases + counts.out_map_aliases);
        let raw = headers + self.input_size + 4 * counts.objects + 2 * counts.sized_out_pointers;
        2 + special + descriptors + raw.div_ceil(4) + 2 * counts.out_pointers
    }

    /// Returns the size of a reply in words, including `headers` bytes in the raw data.
    const fn reply_words(&self, headers: usize) -> usize {
        let counts = &self.reply;
        let special = 1 + counts.copy_handles + counts.move_handles + counts.objects;
        let raw = headers + self.output_size + 4 * counts.objects;
        2 + special + 2 * self.request.out_pointers + raw.div_ceil(4)
    }

    pub const fn argument(&self, index: usize) -> Place {
        self.arguments[index]
    }

    pub const fn output(&self, index: usize) -> Place {
        self.outputs[index]
    }

    /// Returns the header of a TIPC request.
    pub(crate) const fn tipc_counts(&self) -> MessageCounts {
        MessageCounts {
            pointers: 0,
            sends: self.request.in_map_aliases,
            receives: self.request.out_map_aliases,
            exchanges: 0,
            raw: self.input_size / 4,
            receive_list: ReceiveListCountType::NONE,
        }
    }

    /// Returns the header for the process ID and the handles of a request.
    pub(crate) const fn request_special(&self) -> SpecialHeader {
        let copy_handles = self.request.copy_handles;
        match self.takes_process_id || copy_handles > 0 {
            true => SpecialHeader::new(self.takes_process_id, copy_handles, 0),
            false => SpecialHeader::NONE,
        }
    }

    pub(crate) fn buffers(&self) -> &[BufferKind] {
        &self.buffers[..self.buffer_count]
    }
}
