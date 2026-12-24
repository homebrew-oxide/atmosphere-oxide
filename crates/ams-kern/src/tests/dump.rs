// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern_core::address::PAGE_SIZE;
use ams_kern_memory::pages::manager::Pool;
use ams_svc::{CreateProcessParameter, KernelDebugType, MemoryPermission, TICKS_PER_SECOND};

use super::*;
use crate::dump::print_to;
use crate::memory;
use crate::simulation::{capabilities, new_resource_limit};

const ALL: u64 = u64::MAX;
const KERNEL: u64 = u64::MAX - 1;

fn dump(kind: KernelDebugType, argument: u64) -> String {
    let mut text = String::new();
    print_to(&mut text, kind, argument).unwrap();
    text
}

/// Asserts that a text has lines that start with each of these, in this order.
#[track_caller]
fn assert_lines(text: &str, expected: &[&str]) {
    let mut lines = text.lines();
    for start in expected {
        let is_found = lines.any(|line| line.trim_start().starts_with(start));
        assert!(is_found, "{start:?} is missing in\n{text}");
    }
}

#[test]
fn objects_of_a_process_are_visible() {
    let kernel = Kernel::new();
    kernel.run(|| {
        let waiter = add_function(|arguments| {
            let event: ReadableEvent = current::process().get(Handle(arguments[0] as u32)).unwrap();
            sync::wait(&[event.0.key()], Timeout::Forever).unwrap();
        });
        let process = new_process(WITH_HEAP, &CALLS, move |_| {
            let process = current::process();
            let id = process.id();
            let heap = heap();
            let name = u64::from_le_bytes(*b"port-a\0\0");
            user::write(heap + 0x10, &name).unwrap();

            let event = Event::new(&process).unwrap();
            let readable = KernelObject::ReadableEvent(event.clone());
            let handle = process.add_handle(readable).unwrap();
            let thread = new_thread(40, waiter, handle.0.into()).unwrap();
            Thread::run(&thread).unwrap();
            thread::sleep(Timeout::Poll);
            let (server, client) = Port::create(3, false, (heap + 0x10).get()).unwrap();
            let port = server.parent().index();
            let KernelObject::ClientSession(session) =
                client.connect(process.resource_limit()).unwrap()
            else {
                panic!("the port has light sessions");
            };
            let session_index = session.parent().index();
            for object in [
                KernelObject::ServerPort(server),
                KernelObject::ClientPort(client),
                KernelObject::ClientSession(session),
            ] {
                process.add_handle(object).unwrap();
            }

            let waiting = thread.id();
            assert_lines(
                &dump(KernelDebugType::HANDLE, id),
                &[
                    "Dump Handle",
                    &format!("Process ID={id} (simulation)"),
                    &format!("Handle {:08x} Obj={}", handle.0, event.index()),
                    &format!("Waiting Thread ID={waiting} of Process ID={id}"),
                    "5/64 used.",
                ],
            );
            assert_lines(
                &dump(KernelDebugType::PORT, ALL),
                &[
                    &format!("Dump Port Process ID={id} (simulation)"),
                    "port-a: Handle ",
                    &format!("Session={session_index} Process ID={id} (simulation)"),
                ],
            );
            assert!(dump(KernelDebugType::PORT, id).contains(&format!("Port={port} Cur=1 Max=3")));

            let threads = dump(KernelDebugType::THREAD, ALL);
            assert!(threads.contains("(kernel)"));
            let summary = format!("Thread ID={waiting} Pri=40 Waiting KernelStack=");
            assert_lines(&threads, &[&summary]);
            let objects = dump(KernelDebugType::KERNEL_OBJECT, ALL);
            let resources = format!("Process ID={id} (simulation) Thread 2 / Event 1 / PageTable ");
            assert_lines(&objects, &["Event  ", &resources, "Kernel Heap Size"]);

            let blocks = dump(KernelDebugType::MEMORY, id);
            let heap = format!(
                "0x{:010x} - 0x{:010x} (     2048 KB) rw- ---- [0, 0] NORMAL",
                heap.get(),
                heap.get() + HEAP_SIZE as u64 - 1
            );
            assert_lines(&blocks, &[&heap, "Heap              2048 KB"]);
            assert!(dump(KernelDebugType::PAGE_TABLE, id).lines().count() > 3);
            assert_lines(&dump(KernelDebugType::MEMORY, KERNEL), &["0x"]);

            event.signal();
        });
        assert_eq!(run_to_end(&process), -1);
        let state = format!("Process ID={} (simulation) index=", process.id());
        let processes = dump(KernelDebugType::PROCESS, ALL);
        assert_lines(&processes, &[&state]);
        assert!(processes.contains("State=TERMINATED"));
        assert_eq!(dump(KernelDebugType::SUSPEND_PROCESS, process.id()), "");
    });
}

#[test]
fn backtraces_name_the_functions() {
    const HEADER: usize = 0x80;
    const DYNAMIC: usize = PAGE_SIZE + 0x100;
    const HASH: usize = PAGE_SIZE + 0x200;
    const NAMES: usize = PAGE_SIZE + 0x300;
    // One of the symbols is on two pages.
    const SYMBOLS: usize = 2 * PAGE_SIZE - 0x20;

    let kernel = Kernel::new();
    kernel.run(|| {
        let main = add_function(|_| {
            let code = current::process().program().code_address.get();
            let frame = UserFrame::current().unwrap();
            let mut registers = frame.read();
            let stack = registers.sp - 0x20;
            user::write(ProcessAddress::new(stack), &0_u64).unwrap();
            user::write(ProcessAddress::new(stack + 8), &0x1234_u64).unwrap();
            registers.pc = code + 0x44;
            registers.x[29] = stack;
            registers.x[30] = code + 0x28;
            frame.write(&registers);

            let text = dump(KernelDebugType::THREAD_CALL_STACK, current::thread().id());
            let (pc, link) = (code + 0x44, code + 0x28);
            assert_lines(
                &text,
                &[
                    "Registers",
                    &format!("X[29]: {stack:#018x}"),
                    "User Backtrace",
                    &format!("{pc:#018x} [module + 0x44] (main + 0x4)"),
                    &format!("{link:#018x} [module + 0x28] (first + 0x8)"),
                    "0x0000000000001234",
                ],
            );
            assert!(text.ends_with("0x0000000000001234\n\n"));
        });
        let parameter = CreateProcessParameter {
            code_address: main.get(),
            code_num_pages: 3,
            flags: WITH_HEAP,
            ..Default::default()
        };
        let calls = capabilities(&CALLS).into_iter().map(Ok);
        let limit = new_resource_limit();
        let process = Process::new(&parameter, calls, &limit, Pool::System).unwrap();

        let table = process.page_table();
        let write = |offset: usize, bytes: &[u8]| {
            for (address, byte) in (offset..).zip(bytes) {
                let physical = table.physical_address(main + address).unwrap();
                memory::get().linear().write(physical, &[*byte]);
            }
        };
        let write_words = |offset: usize, words: &[u32]| {
            for (index, word) in words.iter().enumerate() {
                write(offset + index * 4, &word.to_le_bytes());
            }
        };
        write_words(4, &[HEADER as u32]);
        write(HEADER, b"MOD0");
        write_words(HEADER + 4, &[(DYNAMIC - HEADER) as u32]);
        write_words(PAGE_SIZE, &[0, 6]);
        write(PAGE_SIZE + 8, b"module");
        for (index, (tag, value)) in [(5, NAMES), (4, HASH), (6, SYMBOLS), (0, 0)]
            .into_iter()
            .enumerate()
        {
            write_words(DYNAMIC + index * 16, &[tag, 0, value as u32, 0]);
        }
        write_words(HASH, &[1, 4]);
        write(NAMES, b"\0first\0data\0main\0");
        let symbol = |index: usize, name: u32, info: u32, start: u32, size: u32| {
            let words = [name, 1 << 16 | info, start, 0, size, 0];
            write_words(SYMBOLS + index * 24, &words);
        };
        symbol(1, 1, 0x12, 0x20, 8);
        symbol(2, 7, 0x11, 0x40, 0x20);
        symbol(3, 12, 0x12, 0x40, 0x20);
        let set = |page: usize, num_pages: usize, permission| {
            let (start, size) = (main + page * PAGE_SIZE, num_pages * PAGE_SIZE);
            table.set_process_memory_permission(start, size, permission)
        };
        set(0, 1, MemoryPermission::READ_EXECUTE).unwrap();
        set(1, 2, MemoryPermission::READ).unwrap();
        assert_eq!(run_to_end(&process), -1);
    });
}

#[test]
fn utilization_is_measured_for_a_second() {
    let kernel = Kernel::new();
    let log = Log::default();
    let id = kernel.run({
        let log = log.clone();
        move || {
            let process = new_process(BITS_64, &CALLS, |_| {
                thread::sleep(Timeout::At(timer::tick() + TICKS_PER_SECOND / 2));
                timer::advance_to(timer::tick() + TICKS_PER_SECOND / 4);
            });
            let measure = add_function(move |arguments| {
                log.add(dump(KernelDebugType::CPU_UTILIZATION, arguments[0]));
            });
            let id = process.id();
            run_process(&process);
            let observer = new_process(BITS_64, &CALLS, move |_| {
                let priority = current::thread().control();
                let base = || sched::lock().base_priority(priority.key()).value();
                let before = base();
                Thread::run(&new_thread(44, measure, id).unwrap()).unwrap();
                Thread::run(&new_thread(44, measure, ALL).unwrap()).unwrap();
                assert_eq!(base(), before);
            });
            run_process(&observer);
            id
        }
    });
    kernel.simulation.base.advance(2 * TICKS_PER_SECOND);
    kernel.run(|| ());
    let text = log.take().concat();
    let owner = format!("Process ID={id} (simulation)");
    for line in [
        format!(" 25.0% pri=44 af=1 {owner}\n"),
        format!("\n 25.0% {owner}\n"),
    ] {
        assert!(text.contains(&line), "{line:?} is missing in\n{text}");
    }
}
