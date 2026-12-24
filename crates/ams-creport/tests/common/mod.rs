// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Programs that crashed.

#![allow(dead_code)]

use ams_svc_user::aarch64::ThreadContext;
use ams_svc_user::simulation::{OtherMemory, OtherProcess, OtherThread};
use ams_svc_user::{
    BreakReason, CreateProcessParameterFlag, DebugInfo, MemoryPermission, MemoryState,
    SpecificException,
};

pub const PROCESS: u64 = 0x86;
pub const PROGRAM: u64 = 0x0100_0000_0000_1234;
pub const FIRST_MODULE: u64 = 0x800_0000;
pub const SECOND_MODULE: u64 = FIRST_MODULE + MODULE_SIZE;
pub const MODULE_SIZE: u64 = 0x5000;
pub const STACK: u64 = 0x3000_0000;
pub const STACK_SIZE: u64 = 0x2000;
pub const TLS: u64 = 0x4000_0000;
pub const THREAD_TYPES: u64 = 0x5000_0000;
pub const MESSAGE: u64 = 0x6000_0000;

const READ_ONLY: usize = 0x1000;
const DATA: usize = 0x4000;

pub fn put(bytes: &mut [u8], offset: usize, value: &[u8]) {
    bytes[offset..offset + value.len()].copy_from_slice(value);
}

pub fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    put(bytes, offset, &value.to_le_bytes());
}

pub fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
    put(bytes, offset, &value.to_le_bytes());
}

/// A function in the symbol table: its name, type, section, address and size.
pub type Symbol<'a> = (&'a str, u8, u16, u64, u64);

/// What is at the start of the read-only data.
pub enum Path<'a> {
    Name(&'a [u8]),
    /// Old programs have an offset instead.
    DataOffset,
}

/// Returns the code, read-only data and data of a module.
pub fn module(address: u64, path: Path<'_>, id: u8, symbols: &[Symbol<'_>]) -> Vec<OtherMemory> {
    const HEADER: usize = 0x100;
    const DYNAMIC: usize = 0x800;
    const HASH: usize = 0x900;
    const SYMBOLS: usize = 0xA00;
    const STRINGS: usize = 0x1800;

    let mut text = vec![0; READ_ONLY];
    put_u32(&mut text, 4, HEADER as u32);
    put(&mut text, HEADER, b"MOD0");
    put_u32(&mut text, HEADER + 4, (READ_ONLY + DYNAMIC - HEADER) as u32);

    let mut read_only = vec![0; DATA - READ_ONLY];
    match path {
        Path::Name(path) => {
            put_u32(&mut read_only, 4, path.len() as u32);
            put(&mut read_only, 8, path);
        }
        Path::DataOffset => put_u64(&mut read_only, 0, DATA as u64),
    }
    let entries = [
        (1, 0),
        (4, READ_ONLY + HASH),
        (5, READ_ONLY + STRINGS),
        (6, READ_ONLY + SYMBOLS),
        (0, 0),
    ];
    for (index, (tag, value)) in entries.into_iter().enumerate() {
        put_u64(&mut read_only, DYNAMIC + index * 16, tag);
        put_u64(&mut read_only, DYNAMIC + index * 16 + 8, value as u64);
    }
    put_u32(&mut read_only, HASH + 4, symbols.len() as u32);
    let mut name_offset = 1;
    for (index, &(name, kind, section, start, size)) in symbols.iter().enumerate() {
        let symbol = SYMBOLS + index * 0x18;
        put_u32(&mut read_only, symbol, name_offset as u32);
        read_only[symbol + 4] = kind;
        put(&mut read_only, symbol + 6, &section.to_le_bytes());
        put_u64(&mut read_only, symbol + 8, start);
        put_u64(&mut read_only, symbol + 16, size);
        put(&mut read_only, STRINGS + name_offset, name.as_bytes());
        name_offset += name.len() + 1;
    }
    if id != 0 {
        let note = read_only.len() - 0x100;
        put(&mut read_only, note, b"GNU\0");
        for offset in 0..0x14 {
            read_only[note + 4 + usize::from(offset)] = id.wrapping_add(offset);
        }
    }

    use MemoryPermission as Permission;
    vec![
        OtherMemory::new(address, MemoryState::CODE, Permission::READ_EXECUTE, text),
        OtherMemory::new(
            address + READ_ONLY as u64,
            MemoryState::CODE,
            Permission::READ,
            read_only,
        ),
        OtherMemory::new(
            address + DATA as u64,
            MemoryState::CODE_DATA,
            Permission::READ_WRITE,
            vec![0; MODULE_SIZE as usize - DATA],
        ),
    ]
}

/// Which layout the thread type has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadKind {
    Version(u16),
    /// The name is somewhere else.
    Renamed,
    Libnx,
}

/// Adds a thread with its stack, its thread-local storage and its name.
///
/// `frames` has the return addresses.
pub fn add_thread(
    process: &mut OtherProcess,
    kind: ThreadKind,
    name: &[u8],
    pc: u64,
    frames: &[u64],
) {
    let index = process.threads.len();
    let is_64_bit = process
        .flags
        .contains(CreateProcessParameterFlag::IS_64_BIT);
    let stack = STACK + index as u64 * 0x10000;
    let tls = TLS + index as u64 * 0x1000;
    let thread_type = THREAD_TYPES + index as u64 * 0x1000;

    let mut bytes: Vec<u8> = (0..STACK_SIZE).map(|offset| (offset / 7) as u8).collect();
    let first_frame = 0x1200;
    for (frame, &return_address) in frames.iter().enumerate() {
        let offset = first_frame + frame * 0x20;
        let next = match frame + 1 < frames.len() {
            true => stack + offset as u64 + 0x20,
            false => 0,
        };
        match is_64_bit {
            true => {
                put_u64(&mut bytes, offset, next);
                put_u64(&mut bytes, offset + 8, return_address);
            }
            false => {
                put_u32(&mut bytes, offset, next as u32);
                put_u32(&mut bytes, offset + 4, return_address as u32);
            }
        }
    }
    let permission = MemoryPermission::READ_WRITE;
    let memory = OtherMemory::new(stack, MemoryState::STACK, permission, bytes);
    process.memory.push(memory);

    let mut bytes: Vec<u8> = (0..0x1000).map(|offset| (offset / 3) as u8).collect();
    let magic = match kind {
        ThreadKind::Libnx => *b"!TV$",
        _ => [0; 4],
    };
    put(&mut bytes, 0x1E0, &magic);
    put_u64(&mut bytes, 0x1F8, thread_type);
    let state = MemoryState::THREAD_LOCAL;
    let memory = OtherMemory::new(tls, state, permission, bytes);
    process.memory.push(memory);

    let version = match kind {
        ThreadKind::Version(version) => version,
        _ => 0,
    };
    let name_offset = match version {
        1 => 0x180,
        _ => 0x188,
    };
    let mut bytes = vec![0; 0x1000];
    put(&mut bytes, 0x46, &version.to_le_bytes());
    put(&mut bytes, name_offset, name);
    let name_address = match kind {
        ThreadKind::Renamed => 0x1234,
        _ => thread_type + name_offset as u64,
    };
    put_u64(&mut bytes, name_offset + 0x20, name_address);
    let memory = OtherMemory::new(thread_type, MemoryState::NORMAL, permission, bytes);
    process.memory.push(memory);

    let mut context = ThreadContext {
        pc,
        pstate: 0x6000_0000,
        fpcr: 1,
        fpsr: 2,
        tpidr: 3,
        ..ThreadContext::default()
    };
    for (index, register) in context.r.iter_mut().enumerate() {
        *register = index as u64 * 0x1111;
    }
    for (index, register) in context.v.iter_mut().enumerate() {
        *register = index as u128 * 0x0123_4567_89AB_CDEF_0011;
    }
    let frame = match frames {
        [] => 0,
        _ => stack + first_frame as u64,
    };
    let (sp, lr) = (stack + 0x1188, pc.wrapping_sub(0x10));
    if is_64_bit {
        (context.fp, context.sp, context.lr) = (frame, sp, lr);
    } else {
        (context.r[11], context.r[13], context.r[14]) = (frame, sp, lr);
    }
    let id = 0x100 + index as u64;
    process.threads.push(OtherThread::new(id, tls, context));
}

/// Lets the first thread crash.
pub fn crash(process: &mut OtherProcess, address: u64, specific: SpecificException) {
    process.crash = Some((0x100, DebugInfo::Exception { address, specific }));
}

/// Gives an application the memory for its last words.
pub fn add_dying_message(process: &mut OtherProcess, message: &[u8], size: u64) {
    let mut region = vec![0; 0x1000];
    put_u64(&mut region, 0x1C0, MESSAGE);
    put_u64(&mut region, 0x1C8, size);
    let permission = MemoryPermission::READ_WRITE;
    process.user_exception_context_address = MESSAGE + 0x10000;
    process.memory.extend([
        OtherMemory::new(MESSAGE, MemoryState::NORMAL, permission, message.to_vec()),
        OtherMemory::new(
            MESSAGE + 0x10000,
            MemoryState::THREAD_LOCAL,
            permission,
            region,
        ),
    ]);
}

pub const FUNCTION: u8 = 0x12;

/// Returns a program with two modules and two threads that has not crashed yet.
pub fn program(name: &str) -> OtherProcess {
    let mut process = OtherProcess::new(PROCESS, PROGRAM, name);
    process.memory = module(
        FIRST_MODULE,
        Path::Name(b"D:\\build\\rtld.nss"),
        0x10,
        &[
            ("", 0, 0, 0, 0),
            ("table", 0x11, 1, 0x200, 0x400),
            ("imported", FUNCTION, 0, 0x200, 0x400),
            ("absolute", FUNCTION, 0xFFF1, 0x200, 0x400),
            ("_start", FUNCTION, 1, 0x200, 0x80),
            ("_ZN3app4mainEv", FUNCTION, 1, 0x280, 0x100),
        ],
    );
    process
        .memory
        .extend(module(SECOND_MODULE, Path::Name(b""), 0xA0, &[]));
    process
}

/// A part of the system that reads from a bad address.
pub fn data_abort() -> OtherProcess {
    let mut process = program("ptm");
    let frames = [FIRST_MODULE + 0x284, SECOND_MODULE + 0x20, 0x1234];
    let pc = FIRST_MODULE + 0x29C;
    add_thread(&mut process, ThreadKind::Version(0), b"main", pc, &frames);
    let idle = SECOND_MODULE + 0x100;
    add_thread(&mut process, ThreadKind::Libnx, b"worker", idle, &[]);
    crash(
        &mut process,
        pc,
        SpecificException::DataAbort { address: 0x10 },
    );
    process
}

/// An application that ends itself with an error and a message.
pub fn user_break() -> OtherProcess {
    let mut process = program("application");
    process
        .flags
        .insert(CreateProcessParameterFlag::IS_APPLICATION);
    let pc = FIRST_MODULE + 0x210;
    add_thread(&mut process, ThreadKind::Version(1), b"main", pc, &[pc]);
    let message = b"The save data is broken, and nothing works.";
    add_dying_message(&mut process, message, message.len() as u64);
    // The error is in the data of the first module.
    let data = process.bytes(FIRST_MODULE + DATA as u64).unwrap();
    put_u32(data, 0x40, 0xE401);
    let specific = SpecificException::UserBreak {
        reason: BreakReason::ASSERT,
        address: FIRST_MODULE + DATA as u64 + 0x40,
        size: 4,
    };
    crash(&mut process, pc, specific);
    process
}

/// A 32-bit program with an instruction that does not exist.
pub fn undefined_instruction() -> OtherProcess {
    let mut process = program("old");
    process.flags.remove(CreateProcessParameterFlag::IS_64_BIT);
    let pc = SECOND_MODULE + 0x30;
    let frames = [pc + 4, FIRST_MODULE + 0x300];
    add_thread(&mut process, ThreadKind::Renamed, b"main", pc, &frames);
    let instruction = 0xE7FF_DEFE;
    crash(
        &mut process,
        pc,
        SpecificException::UndefinedInstruction { instruction },
    );
    process
}
