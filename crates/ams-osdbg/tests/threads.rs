// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::cell::Cell;

use ams_os::thread::{self, ThreadOptions, ThreadStorage};
use ams_osdbg::{Target, ThreadInfo, ThreadKind};
use ams_results::{Result, osdbg, svc};
use ams_svc::CreateProcessParameterFlag;
use ams_svc_user::simulation;

const THREAD_ID: u64 = 7;
const REGION: u64 = 0x1_0000;
const RECORD: u64 = 0x2_0000;
const NAME: u64 = 0x3_0000;
const STACK: u64 = 0x4_0000;
const STACK_SIZE: u64 = 0x1000;

const FLAGS_64: CreateProcessParameterFlag = CreateProcessParameterFlag::IS_64_BIT
    .union(CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39);
const FLAGS_32: CreateProcessParameterFlag = CreateProcessParameterFlag::ADDRESS_SPACE_32_BIT;

/// A program of which only the memory in the list exists.
#[derive(Default)]
struct Program {
    memory: Vec<(u64, Vec<u8>)>,
    registers: Option<(u64, u64)>,
    priority: Cell<Option<u32>>,
}

impl Program {
    fn write(&mut self, address: u64, bytes: &[u8]) {
        let page = address & !0xFFFF;
        let position = self.memory.iter().position(|(start, _)| *start == page);
        let position = position.unwrap_or_else(|| {
            self.memory.push((page, vec![0; 0x1_0000]));
            self.memory.len() - 1
        });
        let start = (address - page) as usize;
        self.memory[position].1[start..start + bytes.len()].copy_from_slice(bytes);
    }

    fn write_u64s(&mut self, address: u64, values: &[u64]) {
        for (address, value) in (address..).step_by(8).zip(values) {
            self.write(address, &value.to_le_bytes());
        }
    }

    fn write_u32s(&mut self, address: u64, values: &[u32]) {
        for (address, value) in (address..).step_by(4).zip(values) {
            self.write(address, &value.to_le_bytes());
        }
    }

    fn info(&self, flags: CreateProcessParameterFlag) -> Result<ThreadInfo> {
        ThreadInfo::new(self, flags, THREAD_ID, REGION)
    }
}

impl Target for Program {
    fn read(&self, address: u64, buffer: &mut [u8]) -> Result {
        let invalid = Err(svc::INVALID_CURRENT_MEMORY);
        let page = self
            .memory
            .iter()
            .find(|(page, _)| *page == address & !0xFFFF);
        let Some((page, bytes)) = page else {
            return invalid;
        };
        let start = (address - page) as usize;
        let Some(bytes) = bytes.get(start..start + buffer.len()) else {
            return invalid;
        };
        buffer.copy_from_slice(bytes);
        Ok(())
    }

    fn argument_and_stack_pointer(&self, thread_id: u64, _is_64_bit: bool) -> Result<(u64, u64)> {
        assert_eq!(thread_id, THREAD_ID);
        self.registers.ok_or(svc::NOT_FOUND)
    }

    fn priority(&self, thread_id: u64) -> Result<u32> {
        assert_eq!(thread_id, THREAD_ID);
        self.priority.get().ok_or(svc::NOT_FOUND)
    }
}

fn check(info: &ThreadInfo, program: &Program) {
    assert_eq!(info.priority(), 16);
    assert_eq!(info.current_priority(), 12);
    assert_eq!(info.stack_address(), STACK);
    assert_eq!(info.stack_size(), STACK_SIZE);
    assert_eq!(info.argument(), 0x1234);
    assert_eq!(info.function(), 0x5678);
    assert_eq!(info.name(program).unwrap().to_string(), "worker");
}

#[test]
fn reads_official_threads() {
    for version in [0, 1] {
        let mut program = Program::default();
        program.priority.set(Some(28 + 12));
        program.write_u64s(REGION + 0x1F8, &[RECORD]);
        program.write(RECORD + 0x44, &[16, 0, version, 0]);
        program.write_u64s(RECORD + 0x50, &[STACK, STACK_SIZE, 0x1234, 0x5678]);
        let name = if version == 0 { 0x1A8 } else { 0x1A0 };
        program.write_u64s(RECORD + name, &[NAME]);
        program.write(NAME, b"worker\0");
        let info = program.info(FLAGS_64).unwrap();
        assert_eq!(info.kind(), ThreadKind::Official);
        check(&info, &program);

        let mut program = Program::default();
        program.priority.set(Some(28 + 12));
        program.write_u32s(REGION + 0x1FC, &[RECORD as u32]);
        program.write(RECORD + 0x24, &[16, 0, version, 0]);
        let fields = [STACK, STACK_SIZE, 0x1234, 0x5678].map(|field| field as u32);
        program.write_u32s(RECORD + 0x2C, &fields);
        let name = if version == 0 { 0xE8 } else { 0xE4 };
        program.write_u32s(RECORD + name, &[NAME as u32]);
        program.write(NAME, b"worker\0");
        let info = program.info(FLAGS_32).unwrap();
        assert_eq!(info.kind(), ThreadKind::Official);
        check(&info, &program);
    }
}

#[test]
fn rejects_unknown_records() {
    let mut program = Program::default();
    assert_eq!(program.info(FLAGS_64), Err(osdbg::CANNOT_GET_THREAD_INFO));
    program.write_u64s(REGION + 0x1F8, &[RECORD]);
    program.write(RECORD + 0x44, &[0, 0, 2, 0]);
    assert_eq!(
        program.info(FLAGS_64),
        Err(osdbg::UNSUPPORTED_THREAD_VERSION)
    );
}

#[test]
fn finds_threads_that_did_not_run() {
    let mut program = Program::default();
    program.write_u64s(REGION, &[0]);
    program.write_u64s(RECORD, &[0]);
    let kind = |program: &Program| program.info(FLAGS_64).map(|info| info.kind());

    assert!(kind(&program).is_err());
    program.registers = Some((0, 0x100));
    assert!(kind(&program).is_err());
    program.registers = Some((RECORD, 0x100));
    assert_eq!(kind(&program), Ok(ThreadKind::Official));

    let top = STACK + STACK_SIZE;
    program.write_u64s(top, &[RECORD, 0x5678, 0x1234]);
    program.registers = Some((top, top));
    assert_eq!(kind(&program), Ok(ThreadKind::Homebrew));
}

#[test]
fn reads_homebrew_threads() {
    let mut program = Program::default();
    program.write_u32s(REGION + 0x1E0, &[0x2154_5624]);
    program.write_u64s(REGION + 0x1E8, &[RECORD]);
    program.write_u64s(RECORD + 0x10, &[STACK, STACK_SIZE]);

    let mut info = program.info(FLAGS_64).unwrap();
    assert_eq!(info.kind(), ThreadKind::Homebrew);
    assert_eq!((info.priority(), info.current_priority()), (-1, -1));
    assert_eq!((info.function(), info.argument()), (0, 0));
    let name = info.name(&program).unwrap().to_string();
    assert_eq!(name, "libnx Thread_0x0000020000");

    program.priority.set(Some(28 + 16));
    program.write_u64s(STACK + STACK_SIZE, &[RECORD, 0x5678, 0x1234]);
    info.update(&program).unwrap();
    assert_eq!((info.priority(), info.current_priority()), (16, 16));
    assert_eq!((info.function(), info.argument()), (0x5678, 0x1234));
}

/// The memory of this program, except for the thread-local region.
struct Myself(Program);

impl Target for Myself {
    fn read(&self, address: u64, buffer: &mut [u8]) -> Result {
        self.0.read(address, buffer).or_else(|_| {
            for (at, byte) in buffer.iter_mut().enumerate() {
                // SAFETY: the test only looks at the record of a thread that exists.
                *byte = unsafe { (address as *const u8).wrapping_add(at).read_volatile() };
            }
            Ok(())
        })
    }

    fn argument_and_stack_pointer(&self, _thread_id: u64, _is_64_bit: bool) -> Result<(u64, u64)> {
        unreachable!("the region has the pointer")
    }

    fn priority(&self, _thread_id: u64) -> Result<u32> {
        Ok(28)
    }
}

#[test]
fn reads_threads_of_system_modules() {
    static THREAD: ThreadStorage<0x4000> = ThreadStorage::new();

    simulation::run(|| {
        let options = ThreadOptions::new("module thread", 3);
        let thread = THREAD.spawn(&options, || {
            let record = core::ptr::from_ref(thread::current()).addr() as u64;
            let mut program = Program::default();
            program.write_u32s(REGION + 0x1E0, &[0x2154_5624]);
            program.write_u64s(REGION + 0x1E8, &[record + 0xD0]);
            let target = Myself(program);

            let info = ThreadInfo::new(&target, FLAGS_64, THREAD_ID, REGION).unwrap();
            assert_eq!(info.kind(), ThreadKind::Stratosphere);
            assert_eq!((info.priority(), info.current_priority()), (3, 0));
            let (stack, size) = thread::current().stack_region();
            assert_eq!(info.stack_address(), stack as u64);
            assert_eq!(info.stack_size(), size as u64);
            assert_eq!(info.name(&target).unwrap().to_string(), "module thread");
        });
        thread.unwrap().join();
    });
}
