// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;

use ams_results::Result;
use ams_svc_user::aarch64::ThreadContext;
use ams_svc_user::{
    DebugThreadParam, MemoryState, ThreadContextFlag, ThreadState, debug_thread_context,
    debug_thread_param, thread_list,
};
use bytemuck::Pod;

use crate::file::ReportFile;
use crate::process::Process;
use crate::writer::ReportWriter;

const THREAD_COUNT_MAX: usize = 0x60;
const STACK_TRACE_DEPTH_MAX: usize = 0x20;
const NAME_LENGTH_MAX: usize = 0x20;
const DUMP_SIZE: usize = 0x100;

/// Where the thread-local storage of each thread is.
#[derive(Debug)]
pub(crate) struct ThreadTlsMap(Vec<(u64, u64)>);

impl ThreadTlsMap {
    pub fn new() -> Self {
        Self(Vec::with_capacity(THREAD_COUNT_MAX))
    }

    pub fn insert(&mut self, thread_id: u64, address: u64) {
        if self.0.len() < THREAD_COUNT_MAX {
            self.0.push((thread_id, address));
        }
    }

    fn get(&self, thread_id: u64) -> Option<u64> {
        let mut threads = self.0.iter();
        threads
            .find(|(id, _)| *id == thread_id)
            .map(|&(_, address)| address)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ThreadInfo {
    pub context: ThreadContext,
    pub id: u64,
    stack_top: u64,
    stack_bottom: u64,
    pub stack_trace: Vec<u64>,
    tls_address: u64,
    tls: [u8; DUMP_SIZE],
    stack_dump_base: u64,
    stack_dump: [u8; DUMP_SIZE],
    /// Ends with a zero.
    name: [u8; NAME_LENGTH_MAX + 1],
}

impl ThreadInfo {
    /// Returns a thread that nothing is known about.
    pub fn unknown(id: u64) -> Self {
        Self {
            context: ThreadContext::default(),
            id,
            stack_top: 0,
            stack_bottom: 0,
            stack_trace: Vec::new(),
            tls_address: 0,
            tls: [0; DUMP_SIZE],
            stack_dump_base: 0,
            stack_dump: [0; DUMP_SIZE],
            name: [0; NAME_LENGTH_MAX + 1],
        }
    }

    /// Returns nothing if the thread does not run anymore.
    #[doc(alias = "ReadFromProcess")]
    pub fn read(process: &Process, tls: &ThreadTlsMap, id: u64, is_64_bit: bool) -> Option<Self> {
        let debug = process.handle();
        let (_, state) = debug_thread_param(debug, id, DebugThreadParam::STATE).ok()?;
        let state = ThreadState(state);
        if state != ThreadState::WAITING && state != ThreadState::RUNNING {
            return None;
        }

        let mut thread = Self::unknown(id);
        thread.context = debug_thread_context(debug, id, ThreadContextFlag::ALL).ok()?;
        let context = &mut thread.context;
        if !is_64_bit {
            // The kernel leaves the registers with names empty for these programs.
            context.fp = context.r[11];
            context.sp = context.r[13];
            context.lr = context.r[14];
        }

        if let Some(address) = tls.get(id) {
            thread.tls_address = address;
            // Without the names there is still a report.
            let _ = thread.read_tls(process);
        }
        let _ = thread.read_stack(process);
        thread.stack_trace = match is_64_bit {
            true => read_stack_trace::<u64>(process, thread.context.fp),
            false => read_stack_trace::<u32>(process, thread.context.fp),
        };
        Some(thread)
    }

    /// Reads the thread-local storage and the name, which is in the thread type of the SDK.
    fn read_tls(&mut self, process: &Process) -> Result {
        const LIBNX_MAGIC: [u8; 4] = *b"!TV$";

        let mut tls = [0; 0x200];
        process.read(self.tls_address, &mut tls)?;
        self.tls.copy_from_slice(&tls[..DUMP_SIZE]);
        if tls[0x1E0..0x1E4] == LIBNX_MAGIC {
            return Ok(());
        }

        let type_address = value(&tls, 0x1F8);
        let mut thread_type = [0; 0x1C0];
        process.read(type_address, &mut thread_type)?;
        let (name, name_pointer) = match value(&thread_type, 0x46) {
            0_u16 | 0xFFFF => (0x188, 0x1A8),
            1 => (0x180, 0x1A0),
            _ => return Ok(()),
        };
        // The name is only here if nobody set another one.
        if value::<u64>(&thread_type, name_pointer) == type_address.wrapping_add(name as u64) {
            let bytes = &thread_type[name..][..NAME_LENGTH_MAX];
            self.name[..NAME_LENGTH_MAX].copy_from_slice(bytes);
        }
        Ok(())
    }

    #[doc(alias = "TryGetStackInfo")]
    fn read_stack(&mut self, process: &Process) -> Result {
        let sp = self.context.sp;
        let mut mapping = process.mapping(sp)?;
        if mapping.state != MemoryState::STACK {
            // After an overflow the stack pointer is below the stack.
            mapping = process.mapping(mapping.base_address.wrapping_add(mapping.size))?;
            if mapping.state != MemoryState::STACK {
                return Ok(());
            }
        }
        self.stack_bottom = mapping.base_address;
        self.stack_top = mapping.base_address + mapping.size;

        let base = (sp & !0xF).max(self.stack_bottom);
        let base = base.min(self.stack_top - DUMP_SIZE as u64);
        process.read(base, &mut self.stack_dump)?;
        self.stack_dump_base = base;
        Ok(())
    }

    #[doc(alias = "SaveToFile")]
    pub fn write(&self, out: &mut ReportWriter<'_>) {
        writeln!(out, "    Thread ID:                   {:016x}", self.id);
        if self.name[0] != 0 {
            out.line("    Thread Name:                 ", &self.name);
        }
        if self.stack_top != 0 {
            let (bottom, top) = (self.stack_bottom, self.stack_top);
            writeln!(
                out,
                "    Stack Region:                {bottom:016x}-{top:016x}"
            );
        }
        let context = &self.context;
        writeln!(out, "    Registers:");
        for (index, &value) in context.r.iter().enumerate() {
            out.address(
                format_args!("        X[{index:02}]:                   "),
                value,
            );
        }
        out.address(
            format_args!("        FP:                      "),
            context.fp,
        );
        out.address(
            format_args!("        LR:                      "),
            context.lr,
        );
        out.address(
            format_args!("        SP:                      "),
            context.sp,
        );
        out.address(
            format_args!("        PC:                      "),
            context.pc,
        );
        if !self.stack_trace.is_empty() {
            writeln!(out, "    Stack Trace:");
            for (index, &address) in self.stack_trace.iter().enumerate() {
                out.address(
                    format_args!("        ReturnAddress[{index:02}]:       "),
                    address,
                );
            }
        }
        const COLUMNS: &str = "00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f";
        if self.stack_dump_base != 0 {
            writeln!(
                out,
                "    Stack Dump:                               {COLUMNS}"
            );
            out.table(self.stack_dump_base, &self.stack_dump);
        }
        if self.tls_address != 0 {
            writeln!(
                out,
                "    TLS Address:                 {:016x}",
                self.tls_address
            );
            writeln!(
                out,
                "    TLS Dump:                                 {COLUMNS}"
            );
            out.table(self.tls_address, &self.tls);
        }
    }

    #[doc(alias = "DumpBinary")]
    fn dump(&self, file: &mut ReportFile<'_>) {
        file.write(&self.id.to_le_bytes());
        file.write(bytemuck::bytes_of(&self.context));
        file.write(&self.tls_address.to_le_bytes());
        file.write(&self.tls);
        file.write(&self.name);
        file.write(&self.stack_bottom.to_le_bytes());
        file.write(&self.stack_top.to_le_bytes());
        file.write(&self.stack_dump_base.to_le_bytes());
        file.write(&self.stack_dump);
        file.write(&(self.stack_trace.len() as u64).to_le_bytes());
        // Tools that read these files know that there is one byte, not one address, per entry.
        let addresses = bytemuck::cast_slice(&self.stack_trace);
        file.write(&addresses[..self.stack_trace.len()]);
    }
}

fn value<T: Pod>(bytes: &[u8], offset: usize) -> T {
    bytemuck::pod_read_unaligned(&bytes[offset..][..size_of::<T>()])
}

/// Follows the frame pointers. `T` has the size of a pointer of the program.
fn read_stack_trace<T: Pod + Into<u64>>(process: &Process, mut frame: u64) -> Vec<u64> {
    let mut trace = Vec::new();
    while trace.len() < STACK_TRACE_DEPTH_MAX
        && frame != 0
        && frame.is_multiple_of(size_of::<T>() as u64)
        && let Ok([next, return_address]) = read_frame::<T>(process, frame)
    {
        trace.push(return_address.into());
        frame = next.into();
    }
    trace
}

#[doc(alias = "StackFrame")]
fn read_frame<T: Pod>(process: &Process, address: u64) -> Result<[T; 2]> {
    let mut frame = [T::zeroed(); 2];
    process.read(address, bytemuck::cast_slice_mut(&mut frame))?;
    Ok(frame)
}

#[derive(Debug)]
pub(crate) struct ThreadList(Vec<ThreadInfo>);

impl ThreadList {
    #[doc(alias = "ReadFromProcess")]
    pub fn read(process: &Process, tls: &ThreadTlsMap, is_64_bit: bool) -> Self {
        let mut ids = [0; THREAD_COUNT_MAX];
        let count = thread_list(&mut ids, process.handle()).unwrap_or(0);
        let ids = &ids[..count.min(THREAD_COUNT_MAX)];
        let mut threads = Vec::with_capacity(ids.len());
        threads.extend(
            ids.iter()
                .filter_map(|&id| ThreadInfo::read(process, tls, id, is_64_bit)),
        );
        Self(threads)
    }

    pub fn as_slice(&self) -> &[ThreadInfo] {
        &self.0
    }

    #[doc(alias = "SaveToFile")]
    pub fn write(&self, out: &mut ReportWriter<'_>) {
        writeln!(out, "Number of Threads:               {:02}", self.0.len());
        for (index, thread) in self.0.iter().enumerate() {
            writeln!(out, "Threads[{index:02}]:");
            thread.write(out);
        }
    }

    /// Writes all threads for tools.
    #[doc(alias = "DumpBinary")]
    pub fn dump(&self, file: &mut ReportFile<'_>, crashed_thread_id: u64) {
        file.write(b"DTI2");
        file.write(&(self.0.len() as u32).to_le_bytes());
        file.write(&crashed_thread_id.to_le_bytes());
        for thread in &self.0 {
            thread.dump(file);
        }
    }
}
