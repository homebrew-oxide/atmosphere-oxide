// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The commands of the debugger that need the program or nothing at all.

use ams_results::Error;
use ams_svc_user::{DebugInfo, ThreadContextFlag, debug_active_process, debug_event, process_list};

use crate::annex::{Annex, Contents, Piece, push_name};
use crate::debug_registers::{Access, is_watchable};
use crate::documents;
use crate::packet::MAX_PACKET_SIZE;
use crate::process::{DebugProcess, MAX_THREADS};
use crate::registers::{self, Register};
use crate::text::{Text, decode_memory, hex_digit, leading_number, until_zero};

/// The size of the buffer for memory that is read or written at once.
pub const MEMORY_BUFFER_SIZE: usize = 0x4000;

const MAX_PROCESSES: usize = 0x50;

/// The command did not work. The debugger only gets the number one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failed;

impl From<Error> for Failed {
    fn from(_: Error) -> Self {
        Self
    }
}

type Result = core::result::Result<(), Failed>;

/// What a thread does when the program continues.
#[doc(alias = "ContinueMode")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Continue,
    Step,
}

/// What the commands work with.
pub struct Commands<'a, 'b> {
    pub process: &'a mut DebugProcess,
    pub reply: &'a mut Text<'b>,
    pub memory: &'a mut [u8; MEMORY_BUFFER_SIZE],
    pub annex: &'a mut Annex,
    /// Packets need no confirmation any more.
    pub no_ack: &'a mut bool,
    /// The debugger will not get the program back.
    pub is_killed: &'a mut bool,
}

impl Commands<'_, '_> {
    /// Runs the command in a packet. A command that is not known gets an empty reply.
    #[doc(alias = "ProcessPacket")]
    pub fn run(&mut self, packet: &[u8]) -> Result {
        let Some((command, arguments)) = packet.split_first() else {
            return Ok(());
        };
        match command {
            b'!' => self.ok(),
            b'?' => {
                self.stop_reason();
                Ok(())
            }
            b'D' => {
                self.process.detach();
                self.ok()
            }
            b'G' => self.write_registers(arguments),
            b'H' => self.select_thread(arguments),
            b'M' => self.write_memory(arguments),
            b'P' => self.write_register(arguments),
            b'Q' if arguments.starts_with(b"StartNoAckMode") => {
                *self.no_ack = true;
                self.ok()
            }
            b'T' => self.is_thread_alive(arguments),
            b'Z' => self.set_breakpoint(arguments),
            b'c' => self.resume(),
            b'g' => {
                let result = self.read_registers();
                *self.is_killed |= result.is_err();
                // The debugger learns it from the empty reply.
                Ok(())
            }
            b'k' => {
                self.process.terminate();
                *self.is_killed = true;
                Ok(())
            }
            b'm' => self.read_memory(arguments),
            b'p' => self.read_register(arguments),
            b'q' => self.query(arguments),
            b'v' => match arguments.strip_prefix(b"Cont") {
                Some(actions) => self.resume_threads(actions),
                None => Ok(()),
            },
            b'z' => self.clear_breakpoint(arguments),
            _ => Ok(()),
        }
    }

    #[doc(alias = "AppendReplyOk")]
    fn ok(&mut self) -> Result {
        self.reply.push(b"OK");
        Ok(())
    }

    fn require_process(&self) -> Result {
        match self.process.is_attached() {
            true => Ok(()),
            false => Err(Failed),
        }
    }

    #[doc(alias = "QuestionMark")]
    fn stop_reason(&mut self) {
        if !self.process.is_attached() {
            self.reply.push(b"W00");
        } else if self.process.last_thread_id() == 0 {
            self.reply.push(b"X01");
        } else {
            self.stop_reply();
        }
    }

    /// Tells where and why the program stopped.
    #[doc(alias = "AppendStopReplyPacket")]
    pub fn stop_reply(&mut self) {
        let signal = self.process.last_signal as u8;
        self.reply.print(format_args!("T{signal:02X}"));

        let thread_id = self.process.last_thread_id();
        let groups = ThreadContextFlag::GENERAL | ThreadContextFlag::CONTROL;
        let context = self.process.context(thread_id, groups);
        let is_64_bit = self.process.is_64_bit();
        registers::write_important(&context.unwrap_or_default(), is_64_bit, self.reply);

        let process_id = self.process.process_id();
        let core = self.process.current_core(thread_id).unwrap_or(0);
        self.reply.print(format_args!(
            "thread:p{process_id:x}.{thread_id:x};core:{core};"
        ));
    }

    #[doc(alias = "Hg")]
    fn select_thread(&mut self, arguments: &[u8]) -> Result {
        self.require_process()?;
        let Some((b'g' | b'G', thread)) = arguments.split_first() else {
            return Err(Failed);
        };
        let has_context = |thread_id| {
            let context = self.process.context(thread_id, ThreadContextFlag::CONTROL);
            context.is_ok()
        };
        let mut threads = self.process.thread_ids();
        let chosen = match thread_in(thread).ok_or(Failed)? {
            None if threads.any(has_context) => None,
            None => return Err(Failed),
            Some(0) => Some(threads.next()),
            Some(thread_id) => Some(threads.find(|other| *other == thread_id)),
        };
        drop(threads);
        // The debugger can also choose all threads, which changes nothing.
        if let Some(thread_id) = chosen {
            let thread_id = thread_id.filter(|thread_id| has_context(*thread_id));
            self.process.select_thread(thread_id.ok_or(Failed)?);
        }
        self.ok()
    }

    #[doc(alias = "T")]
    fn is_thread_alive(&mut self, arguments: &[u8]) -> Result {
        let thread_id = thread_in(arguments).flatten().ok_or(Failed)?;
        self.process
            .context(thread_id, ThreadContextFlag::CONTROL)?;
        self.ok()
    }

    #[doc(alias = "g")]
    fn read_registers(&mut self) -> Result {
        let thread_id = self.process.selected_thread_id();
        let context = self.process.context(thread_id, ThreadContextFlag::ALL)?;
        registers::write_all(&context, self.process.is_64_bit(), self.reply);
        Ok(())
    }

    #[doc(alias = "G")]
    fn write_registers(&mut self, values: &[u8]) -> Result {
        let thread_id = self.process.selected_thread_id();
        let mut context = self.process.context(thread_id, ThreadContextFlag::ALL)?;
        registers::parse_all(&mut context, self.process.is_64_bit(), values);
        self.process
            .set_context(thread_id, &context, ThreadContextFlag::ALL)?;
        self.ok()
    }

    #[doc(alias = "p")]
    fn read_register(&mut self, arguments: &[u8]) -> Result {
        let is_64_bit = self.process.is_64_bit();
        let register = Register::from_number(leading_number(arguments), is_64_bit);
        let register = register.ok_or(Failed)?;
        let thread_id = self.process.selected_thread_id();
        let context = self
            .process
            .context(thread_id, register.groups(is_64_bit))?;
        register.write(&context, is_64_bit, self.reply);
        Ok(())
    }

    #[doc(alias = "P")]
    fn write_register(&mut self, arguments: &[u8]) -> Result {
        let (number, value) = split(arguments, b'=')?;
        let is_64_bit = self.process.is_64_bit();
        let register = Register::from_number(leading_number(number), is_64_bit).ok_or(Failed)?;
        let groups = register.groups(is_64_bit);
        let thread_id = self.process.selected_thread_id();
        let mut context = self.process.context(thread_id, groups)?;
        // It is no error for the debugger if the value is incomplete and the register stays.
        register.parse(&mut context, is_64_bit, value);
        self.process.set_context(thread_id, &context, groups)?;
        self.ok()
    }

    #[doc(alias = "m")]
    fn read_memory(&mut self, arguments: &[u8]) -> Result {
        let (address, size) = split(arguments, b',')?;
        let memory = part(self.memory, size)?;
        self.process.read_memory(memory, leading_number(address))?;
        self.reply.push_hex(memory);
        Ok(())
    }

    #[doc(alias = "M")]
    fn write_memory(&mut self, arguments: &[u8]) -> Result {
        let (address, rest) = split(arguments, b',')?;
        let (size, data) = split(rest, b':')?;
        let memory = part(self.memory, size)?;
        if !decode_memory(data, memory) {
            return Err(Failed);
        }
        self.process.write_memory(memory, leading_number(address))?;
        self.ok()
    }

    #[doc(alias = "Z")]
    fn set_breakpoint(&mut self, arguments: &[u8]) -> Result {
        let (kind, address, size) = breakpoint_in(arguments)?;
        // The debugger tries another kind after an empty reply.
        match kind {
            0 | 1 if !matches!(size, 2 | 4) => return Ok(()),
            0 => self
                .process
                .set_software_breakpoint(address, size as usize, false)?,
            1 => self.process.set_hardware_breakpoint(address)?,
            _ if !is_watchable(address, size) => return Ok(()),
            _ => {
                let access = Access {
                    read: kind != 2,
                    write: kind != 3,
                };
                self.process.set_watchpoint(address, size, access)?;
            }
        }
        self.ok()
    }

    #[doc(alias = "z")]
    fn clear_breakpoint(&mut self, arguments: &[u8]) -> Result {
        let (kind, address, _) = breakpoint_in(arguments)?;
        match kind {
            0 => self.process.clear_software_breakpoint(address),
            1 => self.process.clear_hardware_breakpoint(address),
            _ => self.process.clear_watchpoint(address)?,
        }
        self.ok()
    }

    #[doc(alias = "c")]
    fn resume(&mut self) -> Result {
        let thread_id = self.process.selected_thread_id();
        let is_last = thread_id == self.process.last_thread_id();
        self.process.resume(is_last.then_some(thread_id))?;
        self.ok()
    }

    #[doc(alias = "vCont")]
    #[doc(alias = "ParseVCont")]
    fn resume_threads(&mut self, actions: &[u8]) -> Result {
        if actions.starts_with(b"?") {
            self.reply.push(b"vCont;c;C;s;S;");
            return Ok(());
        }

        let mut thread_ids = [0; MAX_THREADS];
        let mut count = 0;
        for (place, thread_id) in thread_ids.iter_mut().zip(self.process.thread_ids()) {
            *place = thread_id;
            count += 1;
        }
        let thread_ids = &thread_ids[..count];

        let mut chosen = [None; MAX_THREADS];
        let mut others = None;
        let mut actions = actions.split(|character| *character == b';');
        let mut is_empty = true;
        for token in actions.by_ref().filter(|token| !token.is_empty()) {
            is_empty = false;
            // Signals cannot be passed to the program.
            let action = match token[0] {
                b'c' | b'C' => Action::Continue,
                b's' | b'S' => Action::Step,
                _ => continue,
            };
            let thread = split(token, b':').ok();
            match thread.and_then(|(_, thread)| thread_in(thread).flatten()) {
                None | Some(0) => others = Some(action),
                Some(thread_id) => {
                    // The first thread takes the place of one that has ended. The debugger would
                    // wait without end if no thread stops after a step.
                    let index = thread_ids.iter().position(|id| *id == thread_id);
                    chosen[index.unwrap_or(0)] = Some(action);
                }
            }
        }
        if is_empty {
            return Ok(());
        }

        let mut stepped = None;
        for (thread_id, action) in thread_ids.iter().zip(chosen) {
            if action.or(others) == Some(Action::Step) {
                stepped = Some(*thread_id);
                // Without the step, the program stops at the next event.
                let _ = self.process.step(*thread_id);
            }
        }
        let last = self.process.last_thread_id();
        let alone = stepped.filter(|id| *id == last && others != Some(Action::Continue));
        self.process.resume(alone)?;
        self.ok()
    }

    #[doc(alias = "q")]
    fn query(&mut self, query: &[u8]) -> Result {
        if query.starts_with(b"Attached:") {
            self.require_process()?;
            self.reply.push(b"1");
        } else if query.starts_with(b"C") {
            self.require_process()?;
            let process_id = self.process.process_id();
            let thread_id = self.process.last_thread_id();
            self.reply
                .print(format_args!("QCp{process_id:x}.{thread_id:x}"));
        } else if query.starts_with(b"Supported:") {
            self.reply
                .print(format_args!("PacketSize={MAX_PACKET_SIZE:x}"));
            self.reply.push(
                b";multiprocess+;qXfer:osdata:read+;qXfer:features:read+;qXfer:libraries:read+\
                ;qXfer:threads:read+;qXfer:exec-file:read+;swbreak+;hwbreak+;vContSupported+\
                ;QStartNoAckMode+",
            );
        } else if let Some(transfer) = query.strip_prefix(b"Xfer:") {
            return self.transfer(transfer);
        }
        Ok(())
    }

    #[doc(alias = "qXfer")]
    fn transfer(&mut self, transfer: &[u8]) -> Result {
        if let Some(arguments) = transfer.strip_prefix(b"osdata:read:processes:") {
            let piece = piece_in(arguments);
            let write = |text: &mut Text<'_>| write_processes(text);
            let text = self.annex.for_transfer(Contents::Processes, piece, write);
            piece.send(text, self.reply);
            return Ok(());
        }

        self.require_process()?;
        if let Some(arguments) = transfer.strip_prefix(b"features:read:") {
            let (name, piece) = split(arguments, b':')?;
            let document = documents::find(name, self.process.is_64_bit()).ok_or(Failed)?;
            piece_in(piece).send(document, self.reply);
        } else if let Some(arguments) = transfer.strip_prefix(b"threads:read::") {
            let piece = piece_in(arguments);
            let write = |text: &mut Text<'_>| write_threads(self.process, text);
            let text = self.annex.for_transfer(Contents::Threads, piece, write);
            piece.send(text, self.reply);
        } else if let Some(arguments) = transfer.strip_prefix(b"libraries:read::") {
            let piece = piece_in(arguments);
            let write = |text: &mut Text<'_>| write_libraries(self.process, text);
            let text = self.annex.for_transfer(Contents::Libraries, piece, write);
            piece.send(text, self.reply);
        } else if transfer.starts_with(b"exec-file:read:") {
            self.reply.push(b"l");
            self.reply.push(self.process.name());
        } else {
            return Err(Failed);
        }
        Ok(())
    }
}

/// Returns as much of the buffer as a command asks for. All of it would not fit into a reply.
fn part<'a>(
    memory: &'a mut [u8; MEMORY_BUFFER_SIZE],
    size: &[u8],
) -> core::result::Result<&'a mut [u8], Failed> {
    let size = usize::try_from(leading_number(size)).unwrap_or(usize::MAX);
    match size {
        ..MEMORY_BUFFER_SIZE => Ok(&mut memory[..size]),
        _ => Err(Failed),
    }
}

/// Splits a text at the first separator.
fn split(text: &[u8], separator: u8) -> core::result::Result<(&[u8], &[u8]), Failed> {
    let position = text.iter().position(|character| *character == separator);
    let (start, end) = text.split_at(position.ok_or(Failed)?);
    Ok((start, &end[1..]))
}

/// Returns the thread in a text like `p1.2`, where `-1` means all threads. Returns `None` if there
/// is no thread.
fn thread_in(text: &[u8]) -> Option<Option<u64>> {
    let (_, thread) = split(text, b'.').ok()?;
    Some((thread != b"-1").then(|| leading_number(thread)))
}

/// Returns the kind, the address and the size of a breakpoint.
fn breakpoint_in(arguments: &[u8]) -> core::result::Result<(u8, u64, u64), Failed> {
    let [kind @ b'0'..=b'4', b',', range @ ..] = arguments else {
        return Err(Failed);
    };
    let (address, size) = split(range, b',')?;
    Ok((kind - b'0', leading_number(address), leading_number(size)))
}

#[doc(alias = "ParseOffsetLength")]
fn piece_in(text: &[u8]) -> Piece {
    let (offset, size) = split(text, b',').unwrap_or((text, b""));
    // Characters between the digits do not matter.
    let number = |text: &[u8]| {
        let digits = text.iter().filter_map(|character| hex_digit(*character));
        digits.fold(0_u32, |number, digit| number << 4 | u32::from(digit)) as usize
    };
    Piece {
        offset: number(offset),
        size: number(size),
    }
}

/// Lists the processes. Their names come from the first event for a debugger, so those that have a
/// debugger are missing.
#[doc(alias = "qXferOsdataRead")]
fn write_processes(text: &mut Text<'_>) {
    text.push(
        b"<?xml version=\"1.0\"?>\n<!DOCTYPE target SYSTEM \"osdata.dtd\">\n\
        <osdata type=\"processes\">\n",
    );
    let mut process_ids = [0; MAX_PROCESSES];
    let count = process_list(&mut process_ids).unwrap_or(0);
    for process_id in process_ids.iter().take(count) {
        let Ok(debug) = debug_active_process(*process_id) else {
            continue;
        };
        let event = debug_event(debug.raw()).ok().and_then(|event| event.info());
        if let Some(DebugInfo::CreateProcess {
            process_id, name, ..
        }) = event
        {
            text.print(format_args!(
                "<item>\n<column name=\"pid\">{process_id}</column>\n<column name=\"command\">"
            ));
            push_name(text, until_zero(&name));
            text.push(b"</column>\n</item>\n");
        }
    }
    text.push(b"</osdata>");
}

#[doc(alias = "qXferThreadsRead")]
fn write_threads(process: &DebugProcess, text: &mut Text<'_>) {
    text.push(b"<threads>");
    let process_id = process.process_id();
    for thread_id in process.thread_ids() {
        if process.context(thread_id, ThreadContextFlag::ALL).is_err() {
            continue;
        }
        let core = process.current_core(thread_id).unwrap_or(0);
        text.print(format_args!(
            "<thread id=\"p{process_id:x}.{thread_id:x}\" core=\"{core}\" name=\""
        ));
        match process.thread_name(thread_id) {
            Some(name) => push_name(text, name.as_bytes()),
            None => text.print(format_args!("Thread_ID={thread_id}")),
        }
        text.push(b"\" />");
    }
    text.push(b"</threads>");
}

#[doc(alias = "qXferLibrariesRead")]
fn write_libraries(process: &DebugProcess, text: &mut Text<'_>) {
    text.push(b"<library-list>");
    for module in process.modules() {
        text.push(b"<library name=\"");
        push_name(text, module.name());
        text.print(format_args!(
            "{}\"><segment address=\"{:#x}\" /></library>",
            module.extension(),
            module.address
        ));
    }
    text.push(b"</library-list>");
}
