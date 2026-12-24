// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_kern_core::address::PAGE_SIZE;
use ams_kern_core::memory::State;
use ams_kern_memory::pages::group::PageGroup;
use ams_kern_memory::pages::manager::Pool;
use ams_kern_memory::resource::SystemResource;
use ams_svc::{CreateProcessParameter, KernelVersion, MemoryPermission, MemoryState, YieldType};

use super::*;
use crate::memory;
use crate::process::initial_ids;
use crate::simulation::{capabilities, new_resource_limit};

const APPLICATION: CreateProcessParameterFlag = CreateProcessParameterFlag::IS_64_BIT
    .union(CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39)
    .union(CreateProcessParameterFlag::ENABLE_ASLR)
    .union(CreateProcessParameterFlag::IS_APPLICATION);

/// The first page that the descriptors of the simulation can have code in.
const CODE: u64 = 0x1000_0000;

fn parameter(
    flags: CreateProcessParameterFlag,
    code_address: ProcessAddress,
) -> CreateProcessParameter {
    CreateProcessParameter {
        code_address: code_address.get(),
        code_num_pages: 3,
        flags,
        ..Default::default()
    }
}

fn create(
    parameter: &CreateProcessParameter,
    capabilities: &[u32],
    limit: &KRef<ResourceLimit>,
) -> Result<KRef<Process>> {
    let capabilities = capabilities.iter().copied().map(Ok);
    let result = Process::new(parameter, capabilities, limit, Pool::Application);
    slab::destroy_closed();
    result
}

fn used_memory(limit: &KRef<ResourceLimit>) -> usize {
    limit.accounts().current(Resource::PhysicalMemory) as usize
}

#[test]
fn a_process_has_its_own_memory() {
    let kernel = Kernel::new();
    let free = memory::get().manager().free_size();
    let limit = kernel.run(|| {
        const HEAP_SIZE: usize = 0x20_0000;
        let limit = new_resource_limit();
        let main = add_function(|_| {
            let process = current::process();
            let table = process.page_table();
            let stack = UserFrame::current().unwrap().read().sp;
            user::write(ProcessAddress::new(stack - 8), &7_u64).unwrap();
            let used = process.used_memory();
            assert_eq!(used, 3 * PAGE_SIZE + 0x4000);

            // New memory is zero, and only there as long as it is mapped.
            let heap = table.set_heap_size(HEAP_SIZE).unwrap();
            assert_eq!(process.used_own_memory(), used + HEAP_SIZE);
            assert_eq!(user::read::<u64>(heap + HEAP_SIZE - 8), Ok(0));
            user::write(heap + 0x1000, &5_u32).unwrap();
            assert_eq!(user::read::<u32>(heap + 0x1000), Ok(5));
            assert!(user::read::<u32>(heap + HEAP_SIZE).is_err());
            let set = |permission| table.set_memory_permission(heap, PAGE_SIZE, permission);
            set(MemoryPermission::READ).unwrap();
            assert_eq!(user::read::<u32>(heap), Ok(0));
            assert!(user::write(heap, &1_u32).is_err());
            assert_eq!(table.set_heap_size(0), Err(svc::INVALID_CURRENT_MEMORY));
            set(MemoryPermission::READ_WRITE).unwrap();

            // The code is not readable before somebody has written it.
            assert!(user::read::<u32>(process.program().code_address).is_err());
            table.set_heap_size(0).unwrap();
            assert!(user::read::<u32>(heap + 0x1000).is_err());
        });
        let process = create(&parameter(APPLICATION, main), &capabilities(&CALLS), &limit).unwrap();
        assert_eq!(used_memory(&limit), 3 * PAGE_SIZE);
        assert_eq!(process.total_memory(), 1 << 30);
        assert_eq!(process.system_resource_sizes(), (0, 0));
        assert_eq!(run_to_end(&process), -1);
        limit
    });
    kernel.run(move || {
        assert_eq!(used_memory(&limit), 0);
        assert_eq!(memory::get().manager().free_size(), free);
    });
}

#[test]
fn processes_that_cannot_exist_leave_nothing_behind() {
    let kernel = Kernel::new();
    kernel.run(|| {
        let free = memory::get().manager().free_size();
        let limit = new_resource_limit();
        let code = ProcessAddress::new(CODE);
        let good = parameter(APPLICATION, code);
        let words = capabilities(&CALLS);
        let error = |parameter: &CreateProcessParameter, words: &[u32]| {
            let error = create(parameter, words, &limit).unwrap_err();
            assert_eq!(used_memory(&limit), 0);
            assert_eq!(memory::get().manager().free_size(), free);
            error
        };

        // Without a kernel version, and with one that is too new or too old.
        let version = |version: KernelVersion| version.bits() << 15 | 0x3FFF;
        let without_version: Vec<u32> = (words.iter().copied())
            .filter(|word| word.trailing_ones() != 14)
            .collect();
        assert_eq!(error(&good, &without_version), svc::INVALID_COMBINATION);
        for (major, minor) in [(2, 9), (200, 0)] {
            let mut words = without_version.clone();
            words.push(version(KernelVersion::encode(major, minor)));
            assert_eq!(error(&good, &words), svc::INVALID_COMBINATION);
        }
        assert_eq!(error(&good, &[0]), svc::INVALID_ARGUMENT);
        let unreadable = [Ok(words[0]), Err(svc::INVALID_POINTER)];
        let result = Process::new(&good, unreadable, &limit, Pool::Application);
        assert_eq!(result.unwrap_err(), svc::INVALID_POINTER);
        slab::destroy_closed();

        let mut large = good;
        large.code_num_pages = 0x10_0000;
        assert_eq!(error(&large, &words), svc::LIMIT_REACHED);
        large.code_num_pages = 0x7000;
        assert_eq!(error(&large, &words), svc::OUT_OF_MEMORY);
        large.code_num_pages = -1;
        assert_eq!(error(&large, &words), svc::INVALID_MEMORY_REGION);
        let mut secure = good;
        secure.system_resource_num_pages = 1;
        assert_eq!(error(&secure, &words), svc::INVALID_SIZE);
    });
}

#[test]
fn a_process_can_have_its_own_system_resource() {
    const NUM_PAGES: i32 = 0x100;
    const SIZE: usize = NUM_PAGES as usize * PAGE_SIZE;
    let kernel = Kernel::new();
    let run = || {
        let limit = new_resource_limit();
        let main = add_function(|_| {
            let process = current::process();
            let (total, used) = process.system_resource_sizes();
            assert_eq!(total, SIZE);
            assert!(used > 0);
            assert_eq!(process.used_memory() - process.used_own_memory(), SIZE);
            assert_eq!(process.total_memory() - process.total_own_memory(), SIZE);
            process.page_table().set_heap_size(0x20_0000).unwrap();
        });
        let flags = APPLICATION | CreateProcessParameterFlag::OPTIMIZE_MEMORY_ALLOCATION;
        let mut parameter = parameter(flags, main);
        parameter.system_resource_num_pages = NUM_PAGES;
        let process = create(&parameter, &capabilities(&CALLS), &limit).unwrap();
        assert_eq!(used_memory(&limit), SIZE + 3 * PAGE_SIZE);
        run_to_end(&process);
        limit
    };
    for _ in 0..2 {
        let limit = kernel.run(run);
        kernel.run(move || assert_eq!(used_memory(&limit), 0));
    }
}

#[test]
fn initial_processes_get_pages_with_their_code() {
    let kernel = Kernel::new();
    let limit = kernel.run(|| {
        let memory = memory::get();
        let limit = new_resource_limit();
        let mut group = PageGroup::new(&SystemResource::System(memory));
        memory
            .manager()
            .allocate(&mut group, 3, 1, Pool::System.into())
            .unwrap();
        let page = group.blocks().next().unwrap().start;
        memory.linear().write(page, b"code");
        let flags = BITS_64 | CreateProcessParameterFlag::ADDRESS_SPACE_64_BIT_39;
        let main = add_function(|_| {
            let process = current::process();
            assert_eq!(initial_ids(), 1..=process.id());
            let code = process.program().code_address;
            let table = process.page_table();
            assert!(user::read::<u32>(code).is_err());
            let permission = MemoryPermission::READ;
            table
                .set_process_memory_permission(code, 3 * PAGE_SIZE, permission)
                .unwrap();
            assert_eq!(user::read(code), Ok(*b"code"));
            assert_eq!(table.size_of_state(State::CODE), 3 * PAGE_SIZE);
        });
        let parameter = parameter(flags, main);
        // These processes have a version, cores and priorities without asking.
        let words: Vec<u32> = (capabilities(&CALLS).into_iter())
            .filter(|word| ![3, 14].contains(&word.trailing_ones()))
            .collect();
        let process =
            Process::new_initial(&parameter, &group, &words, &limit, Pool::System, false).unwrap();
        assert_eq!(used_memory(&limit), 0);
        limit.add(Resource::PhysicalMemory, 3 * PAGE_SIZE as i64);
        run_to_end(&process);
        limit
    });
    kernel.run(move || assert_eq!(used_memory(&limit), 0));
}

#[test]
fn threads_can_have_a_shadow_stack() {
    let kernel = Kernel::new();
    kernel.run(|| {
        let main = add_function(|_| {
            let process = current::process();
            let table = process.page_table();
            assert_eq!(table.size_of_state(State::SHADOW_STACK), PAGE_SIZE);
            let end = add_function(|_| {});
            let thread = new_thread(30, end, 0).unwrap();
            assert_eq!(table.size_of_state(State::SHADOW_STACK), 2 * PAGE_SIZE);
            let region = table.region(MemoryState::SHADOW_STACK);
            assert!(!table.is_safe_user_pointer(region.start, 4));
            Thread::run(&thread).unwrap();
            sync::wait(&[thread.object()], Timeout::Forever).unwrap();
            drop(thread);
            slab::destroy_closed();
            assert_eq!(table.size_of_state(State::SHADOW_STACK), PAGE_SIZE);
        });
        let flags = APPLICATION | CreateProcessParameterFlag::ENABLE_SHADOW_STACK;
        let limit = new_resource_limit();
        let process = create(&parameter(flags, main), &capabilities(&CALLS), &limit);
        run_to_end(&process.unwrap());
    });
}

#[test]
fn threads_wait_for_their_limit() {
    let kernel = Kernel::new();
    let log = Log::default();
    let written = log.clone();
    kernel.run(move || {
        let limit = new_resource_limit();
        let main = add_function(move |_| {
            let sleeps = add_function(|arguments| {
                thread::sleep(Timeout::At(timer::tick() + arguments[0] as i64));
            });
            let process = current::process();
            let limit = process.resource_limit();
            limit.set_limit(Resource::Threads, 2).unwrap();
            let first = new_thread(30, sleeps, 1000).unwrap();
            assert!(current::thread().is_main());
            assert!(!first.is_main());
            Thread::run(&first).unwrap();
            let start = timer::tick();
            // Nobody has announced to end.
            assert_eq!(new_thread(30, sleeps, 0).unwrap_err(), svc::LIMIT_REACHED);
            log.add(format!("full after {}", timer::tick() - start));
        });
        let process = create(&parameter(APPLICATION, main), &capabilities(&CALLS), &limit).unwrap();
        run_process(&process);
    });
    kernel.simulation.base.advance(2000);
    assert_eq!(written.take(), ["full after 0"]);
}

#[test]
fn the_system_limit_grows_with_its_events() {
    let kernel = Kernel::new();
    let old = kernel.run(|| {
        let limit = kernel::system_resource_limit();
        let old = limit.accounts().limit(Resource::Events);
        limit.set_limit(Resource::Events, 1).unwrap();
        let main = add_function(|_| {
            let process = current::process();
            let first = Event::new(&process).unwrap();
            assert_eq!(Event::new(&process).unwrap_err(), svc::LIMIT_REACHED);
            kernel::set_settings(Settings::DYNAMIC_RESOURCE_LIMITS);
            let fixed = Event::new_within_limit(&process);
            assert_eq!(fixed.unwrap_err(), svc::LIMIT_REACHED);
            let second = Event::new(&process).unwrap();
            kernel::set_settings(Settings::empty());
            let accounts = process.resource_limit().accounts();
            assert_eq!(accounts.limit(Resource::Events), 2);
            assert_eq!(accounts.current(Resource::Events), 2);
            drop((first, second));
        });
        let process = create(&parameter(APPLICATION, main), &capabilities(&CALLS), limit);
        run_to_end(&process.unwrap());
        old
    });
    kernel.run(move || {
        let limit = kernel::system_resource_limit();
        assert_eq!(limit.accounts().current(Resource::Events), 0);
        limit.set_limit(Resource::Events, old).unwrap();
    });
}

#[test]
fn threads_know_what_ran_before() {
    let kernel = Kernel::new();
    kernel.run(|| {
        assert_eq!(kernel::target_firmware(), TargetFirmware::CURRENT);
        let main = add_function(|_| {
            let yields = add_function(|_| {
                let mut frame = UserFrame::current().unwrap().read();
                frame.pc = 0x1234;
                UserFrame::current().unwrap().write(&frame);
                sched::lock().yield_current_thread(YieldType::WITHOUT_CORE_MIGRATION);
            });
            let other = new_thread(44, yields, 0).unwrap();
            let region = other.control().user_region_address();
            Thread::run(&other).unwrap();
            assert_eq!(thread::last_thread().unwrap_err(), svc::NO_THREAD);
            sched::lock().yield_current_thread(YieldType::WITHOUT_CORE_MIGRATION);
            let last = thread::last_thread().unwrap();
            assert_eq!(last.context.pc, 0x1234);
            assert_eq!(last.local_region, region);
            assert!(!last.is_in_call);
        });
        let limit = new_resource_limit();
        let process = create(&parameter(APPLICATION, main), &capabilities(&CALLS), &limit).unwrap();
        run_to_end(&process);
    });
}

#[test]
fn idle_time_is_not_what_ran_before() {
    let kernel = Kernel::new();
    let log = Log::default();
    let written = log.clone();
    kernel.run(move || {
        let process = new_process(BITS_64, &CALLS, move |_| {
            thread::sleep(Timeout::At(timer::tick() + 1000));
            let own = control::current().user_region_address();
            let last = thread::last_thread().map(|last| last.local_region == own);
            log.add(format!("{last:?}"));
        });
        run_process(&process);
    });
    kernel.simulation.base.advance(2000);
    kernel.run(|| ());
    assert_eq!(written.take(), ["Ok(true)"]);
}
