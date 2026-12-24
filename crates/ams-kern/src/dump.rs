// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Messages about the objects of a kernel with debug assertions.

use core::fmt::{self, Display, Write};

use ams_kern_arch::timer;
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::slab::{KRef, Object};
use ams_kern_base::{interrupt, sched, thread as control};
use ams_kern_core::address::{PAGE_SIZE, ProcessAddress};
use ams_kern_core::cpu::{CoreMask, Priority};
use ams_kern_core::memory::{Attribute, Permission, State};
use ams_kern_core::resource::Resource;
use ams_kern_core::scheduler::Timeout;
use ams_kern_memory::pages::dynamic::Usage;
use ams_kern_memory::pages::manager::Pool;
use ams_kern_memory::resource::{SecureSystemResource, SystemResource};
use ams_kern_memory::shared::SharedMemory;
use ams_kern_memory::tables::Table;
use ams_svc::{Handle, KernelDebugType, ProcessActivity, TICKS_PER_SECOND};

use crate::debug::Debug;
use crate::device_space::DeviceSpace;
use crate::event::Event;
use crate::interrupt_event::InterruptEvent;
use crate::io::{IoPool, IoRegion};
use crate::lent_memory::{CodeMemory, TransferMemory};
use crate::light_session::LightSession;
use crate::object::{FromObject, KernelObject, Waitable};
use crate::port::Port;
use crate::process::Process;
use crate::session::{MoreMappings, Session};
use crate::thread::{self, Thread};
use crate::{kernel, log, memory};

mod backtrace;

const KIB: usize = 1 << 10;

/// The argument that means all objects.
const ALL: u64 = -1_i64 as u64;
/// The argument that means the kernel instead of a process.
const KERNEL: u64 = -2_i64 as u64;

/// Prints what a process has asked for. `argument` is the identifier of a thread or
/// of a process, or a number for all of them or for the kernel. Without debug
/// assertions, this does nothing.
#[doc(alias = "KernelDebug")]
pub fn print(kind: KernelDebugType, argument: u64) {
    if cfg!(debug_assertions) {
        // The log itself never fails.
        let _ = print_to(&mut Console, kind, argument);
    }
}

/// The log, in which every message stays in one piece.
struct Console;

impl Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.write_fmt(format_args!("{text}"))
    }

    fn write_fmt(&mut self, message: fmt::Arguments<'_>) -> fmt::Result {
        log::print(message);
        Ok(())
    }
}

#[doc(alias = "KDumpObject")]
pub(crate) fn print_to(out: &mut dyn Write, kind: KernelDebugType, argument: u64) -> fmt::Result {
    let is_chosen = |id| argument == ALL || argument == id;
    let mut threads = Thread::slab()
        .iter()
        .filter(|thread| is_chosen(thread.id()));
    let mut processes = Process::slab()
        .iter()
        .filter(|process| is_chosen(process.id()));
    match kind {
        KernelDebugType::THREAD => {
            writeln!(out, "Dump Thread")?;
            threads.try_for_each(|thread| print_thread(out, &thread))?;
        }
        KernelDebugType::THREAD_CALL_STACK => {
            writeln!(out, "Dump Thread")?;
            threads.try_for_each(|thread| print_call_stack(out, &thread))?;
        }
        KernelDebugType::KERNEL_OBJECT => {
            writeln!(out, "Dump Kernel Object")?;
            print_kernel_objects(out)?;
        }
        KernelDebugType::HANDLE => {
            writeln!(out, "Dump Handle")?;
            processes.try_for_each(|process| print_handles(out, &process))?;
        }
        KernelDebugType::MEMORY if argument == KERNEL => {
            writeln!(out, "Dump Kernel Memory Info")?;
            print_blocks(out, memory::get().page_table())?;
        }
        KernelDebugType::MEMORY => {
            writeln!(out, "Dump Memory Info")?;
            processes.try_for_each(|process| print_memory(out, &process))?;
        }
        KernelDebugType::PAGE_TABLE if argument == KERNEL => {
            writeln!(out, "Dump Kernel PageTable")?;
            print_mappings(out, memory::get().page_table())?;
        }
        KernelDebugType::PAGE_TABLE => {
            writeln!(out, "Dump PageTable")?;
            processes.try_for_each(|process| {
                writeln!(out, "{}", Name(&process))?;
                print_mappings(out, process.page_table())
            })?;
        }
        KernelDebugType::CPU_UTILIZATION => print_utilization(out, argument)?,
        KernelDebugType::PROCESS => {
            writeln!(out, "Dump Process")?;
            processes.try_for_each(|process| {
                let (index, state) = (process.index(), process.state());
                writeln!(out, "{} index={index} State={state:?}", Name(&process))
            })?;
        }
        KernelDebugType::SUSPEND_PROCESS | KernelDebugType::RESUME_PROCESS => {
            let (activity, name) = match kind {
                KernelDebugType::SUSPEND_PROCESS => (ProcessActivity::PAUSED, "Suspend"),
                _ => (ProcessActivity::RUNNABLE, "Resume"),
            };
            let process = Process::from_id(argument);
            if let Some(process) = process.filter(|process| process.set_activity(activity).is_ok())
            {
                writeln!(out, "{name} {}", Name(&process))?;
            }
            return Ok(());
        }
        KernelDebugType::PORT => {
            writeln!(out, "Dump Port")?;
            processes.try_for_each(|process| print_ports(out, &process))?;
        }
        _ => return Ok(()),
    }
    writeln!(out)
}

/// Text that a process has chosen. It ends at the first zero.
struct Text<'a>(&'a [u8]);

impl Display for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = self.0.split(|&byte| byte == 0).next().unwrap_or_default();
        write!(f, "{}", text.escape_ascii())
    }
}

struct Name<'a>(&'a Process);

impl Display for Name<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = Text(&self.0.program().name);
        write!(f, "Process ID={} ({name})", self.0.id())
    }
}

/// The process of a thread.
struct Owner<'a>(&'a Thread);

impl Display for Owner<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.process() {
            Some(process) => Name(process).fmt(f),
            None => f.write_str("(kernel)"),
        }
    }
}

#[doc(alias = "DumpThread")]
fn print_thread(out: &mut dyn Write, thread: &Thread) -> fmt::Result {
    print_thread_summary(out, thread)?;
    let status = thread.control().status();
    let core = status.current_core().index();
    let key = thread.key();
    let (cores, physical_cores, suspension) = {
        let scheduler = sched::lock();
        (
            scheduler.core_mask(key),
            scheduler.physical_core_mask(key),
            scheduler.requested_suspension(key),
        )
    };
    writeln!(
        out,
        "    Run={core} Ideal={} ({:?}) Affinity={:x} ({:x})",
        cores.0,
        physical_cores.0,
        cores.1,
        physical_cores.1.bits(),
    )?;
    if thread.process().is_some() {
        let (dpc, region) = (status.dpc(), thread.control().user_region_address());
        writeln!(
            out,
            "    Suspend: {suspension:?} Dpc: {dpc:?} TLS: {region:?}"
        )?;
    }
    Ok(())
}

fn print_thread_summary(out: &mut dyn Write, thread: &Thread) -> fmt::Result {
    let (state, priority) = {
        let scheduler = sched::lock();
        let key = thread.key();
        (scheduler.state(key), scheduler.priority(key).value())
    };
    writeln!(
        out,
        "Thread ID={} Pri={priority} {state:?} KernelStack={}/{PAGE_SIZE} {}",
        thread.id(),
        thread.stack_usage(),
        Owner(thread),
    )
}

#[doc(alias = "DumpThreadCallStack")]
fn print_call_stack(out: &mut dyn Write, thread: &Thread) -> fmt::Result {
    print_thread_summary(out, thread)?;
    let Some(process) = thread.process() else {
        return Ok(());
    };
    process.while_stopped(thread, || match thread.registers() {
        Some(registers) => {
            backtrace::print_registers(out, &registers)?;
            backtrace::print(out, process, &registers)
        }
        None => Ok(()),
    })
}

#[doc(alias = "DumpKernelObject")]
fn print_kernel_objects(out: &mut dyn Write) -> fmt::Result {
    print_slab::<Event>(out, "Event")?;
    print_slab::<InterruptEvent>(out, "InterruptEvent")?;
    print_slab::<Process>(out, "Process")?;
    print_slab::<Thread>(out, "Thread")?;
    print_slab::<Port>(out, "Port")?;
    print_slab::<SharedMemory>(out, "SharedMemory")?;
    print_slab::<TransferMemory>(out, "TransferMemory")?;
    print_slab::<CodeMemory>(out, "CodeMemory")?;
    print_slab::<DeviceSpace>(out, "DeviceSpace")?;
    print_slab::<Debug>(out, "Debug")?;
    print_slab::<Session>(out, "Session")?;
    print_slab::<LightSession>(out, "LightSession")?;
    print_slab::<MoreMappings>(out, "MoreMappings")?;
    print_slab::<ResourceLimit>(out, "ResourceLimit")?;
    print_slab::<SecureSystemResource>(out, "SecureSystemResource")?;
    print_slab::<IoPool>(out, "IoPool")?;
    print_slab::<IoRegion>(out, "IoRegion")?;
    writeln!(out)?;

    let memory = memory::get();
    let system = SystemResource::System(memory).usages();
    let application = SystemResource::Application(memory).usages();
    print_usage(out, "App Memory Block", application.blocks)?;
    print_usage(out, "Sys Memory Block", system.blocks)?;
    print_usage(out, "Block Info", system.block_infos)?;
    print_usage(out, "Page Table", system.tables)?;
    writeln!(out)?;

    let mut num_tables = 0;
    for process in Process::slab().iter() {
        num_tables += print_resources(out, &process)?;
    }
    writeln!(out, "Process Page Table {num_tables}")?;
    let num_tables = memory.page_table().count_tables();
    writeln!(out, "Kernel Page Table  {num_tables}\n")?;

    print_limits(out)?;
    print_pools(out)
}

fn print_slab<T: Object>(out: &mut dyn Write, name: &str) -> fmt::Result {
    let slab = T::slab();
    let count = slab.capacity();
    let usage = Usage {
        used: count - slab.free(),
        peak: slab.peak(),
        count,
    };
    print_usage(out, name, usage)
}

fn print_usage(out: &mut dyn Write, name: &str, usage: Usage) -> fmt::Result {
    let Usage { used, peak, count } = usage;
    writeln!(out, "{name:<20} Cur={used:6} Peak={peak:6} Max={count:6}")
}

/// Returns the number of page tables of the process.
fn print_resources(out: &mut dyn Write, process: &KRef<Process>) -> Result<usize, fmt::Error> {
    let threads = Thread::slab().iter();
    let threads = threads.filter(|thread| thread.process().is_some_and(|of| of.is(process)));
    let events = Event::slab().iter();
    let events = events.filter(|event| event.owner().is(process));
    let num_tables = process.page_table().count_tables();
    writeln!(
        out,
        "{} Thread {} / Event {} / PageTable {num_tables}",
        Name(process),
        threads.count(),
        events.count(),
    )?;
    if let Some(resource) = process.resource().filter(|resource| resource.is_secure()) {
        let usages = resource.usages();
        if let Some(pages) = usages.pages {
            print_usage(out, "    System Resource", pages)?;
        }
        print_usage(out, "    Memory Block", usages.blocks)?;
        print_usage(out, "    Page Table", usages.tables)?;
        print_usage(out, "    Block Info", usages.block_infos)?;
    }
    Ok(num_tables)
}

fn print_limits(out: &mut dyn Write) -> fmt::Result {
    let accounts = kernel::system_resource_limit().accounts();
    for which in [
        Resource::PhysicalMemory,
        Resource::Threads,
        Resource::Events,
        Resource::TransferMemories,
        Resource::Sessions,
    ] {
        let (current, limit) = (accounts.current(which), accounts.limit(which));
        writeln!(out, "System ResourceLimit {which:?} {current} / {limit}")?;
    }
    for limit in ResourceLimit::slab().iter() {
        let accounts = limit.accounts();
        let current = accounts.current(Resource::PhysicalMemory);
        let index = limit.index();
        let limit = accounts.limit(Resource::PhysicalMemory);
        writeln!(
            out,
            "ResourceLimit {index} PhysicalMemory {current:#x} / {limit:#x}"
        )?;
    }
    writeln!(out)
}

fn print_pools(out: &mut dyn Write) -> fmt::Result {
    let manager = memory::get().manager();
    let size = manager.size();
    let used = size - manager.free_size();
    writeln!(out, "Kernel Heap Size {used:#x} / {size:#x}")?;
    for pool in Pool::ALL {
        let size = manager.pool_size(pool);
        let used = size - manager.pool_free_size(pool);
        writeln!(out, "{pool:?} {used:#x} / {size:#x}")?;
        let mut result = Ok(());
        manager.for_each_free_block_size(pool, |size, count| {
            let size = size / KIB;
            result = result.and_then(|()| writeln!(out, "    {size:7} KiB block x {count}"));
        });
        result?;
    }
    Ok(())
}

fn handles(process: &Process) -> impl Iterator<Item = (Handle, KernelObject)> {
    (0..process.handle_counts().1).filter_map(|index| process.handle_at(index))
}

/// What an object is, with an additional reference.
struct Description<'a>(&'a KernelObject);

impl Display for Description<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        macro_rules! identify {
            ($($variant:ident)+) => {
                match self.0 {
                    $(KernelObject::$variant(object) => {
                        (stringify!($variant), object.index(), object.count() - 1)
                    })+
                }
            };
        }
        let (name, index, count) = identify! {
            Thread Process WritableEvent ReadableEvent InterruptEvent ServerPort ClientPort
            ServerSession ClientSession LightServerSession LightClientSession SharedMemory
            TransferMemory CodeMemory IoPool IoRegion DeviceSpace Debug ResourceLimit
        };
        write!(f, "Obj={index} Ref={count} Type={name}")?;
        match self.0 {
            KernelObject::Thread(thread) => {
                write!(f, " ID={} of {}", thread.id(), Owner(thread))
            }
            KernelObject::Process(process) => write!(f, " {}", Name(process)),
            KernelObject::InterruptEvent(event) => write!(f, " irq={}", event.id().index()),
            KernelObject::ServerPort(port) => write!(f, " Port={}", port.parent().index()),
            KernelObject::ClientPort(port) => write!(f, " Port={}", port.parent().index()),
            KernelObject::ServerSession(session) => {
                write!(f, " Session={}", session.parent().index())
            }
            KernelObject::ClientSession(session) => {
                write!(f, " Session={}", session.parent().index())
            }
            KernelObject::SharedMemory(memory) => {
                let size = memory.size() / KIB;
                write!(f, " Size={size} KB of Process ID={}", memory.owner())
            }
            KernelObject::TransferMemory(memory) => {
                let (pages, owner) = (memory.pages(), Name(memory.owner()));
                let size = pages.size() / KIB;
                write!(f, " Size={size} KB at {:?} of {owner}", pages.address())
            }
            KernelObject::CodeMemory(memory) => {
                let (pages, owner) = (memory.pages(), Name(memory.owner()));
                let size = pages.size() / KIB;
                write!(f, " Size={size} KB at {:?} of {owner}", pages.address())
            }
            _ => Ok(()),
        }
    }
}

#[doc(alias = "DumpHandle")]
fn print_handles(out: &mut dyn Write, process: &Process) -> fmt::Result {
    writeln!(out, "{}", Name(process))?;
    for (handle, object) in handles(process) {
        writeln!(out, "Handle {:08x} {}", handle.0, Description(&object))?;
        if let KernelObject::ServerSession(session) = &object {
            let mut result = Ok(());
            session.parent().for_each_request(|thread, is_received| {
                let name = if is_received { "CurrentReq" } else { "Req" };
                let id = thread.id();
                result = result.and_then(|()| writeln!(out, "    {name} Thread ID={id}"));
            });
            result?;
        }
        if let Some(waitable) = Waitable::from_object(&object) {
            print_waiters(out, &waitable)?;
        }
    }
    let (used, count) = process.handle_counts();
    writeln!(out, "{used}/{count} used.\n")
}

#[doc(alias = "DumpWaiters")]
fn print_waiters(out: &mut dyn Write, object: &Waitable) -> fmt::Result {
    for thread in Thread::slab().iter() {
        let is_waiting = sched::lock().is_waiting_for(thread.key(), object.key());
        if is_waiting {
            writeln!(
                out,
                "    Waiting Thread ID={} of {}",
                thread.id(),
                Owner(&thread)
            )?;
        }
    }
    Ok(())
}

#[doc(alias = "DumpMemory")]
fn print_memory(out: &mut dyn Write, process: &Process) -> fmt::Result {
    writeln!(out, "{}", Name(process))?;
    let table = process.page_table();
    print_blocks(out, table)?;
    writeln!(out, "---")?;
    let shared = SharedMemory::slab().iter();
    let shared = shared.filter(|memory| memory.owner() == process.id());
    let sizes = [
        ("Code", table.size_of_state(State::CODE)),
        ("CodeData", table.size_of_state(State::CODE_DATA)),
        ("AliasCode", table.size_of_state(State::ALIAS_CODE)),
        ("AliasCodeData", table.size_of_state(State::ALIAS_CODE_DATA)),
        ("Heap", table.normal_memory_size()),
        ("SharedMemory", shared.map(|memory| memory.size()).sum()),
        ("InitialStack", process.main_stack_size()),
    ];
    for (name, size) in sizes {
        writeln!(out, "{name:<13} {:8} KB", size / KIB)?;
    }
    let total: usize = sizes.iter().map(|(_, size)| size).sum();
    writeln!(out, "---\nTOTAL         {:8} KB\n", total / KIB)
}

#[doc(alias = "DumpMemoryBlock")]
fn print_blocks(out: &mut dyn Write, table: &Table) -> fmt::Result {
    let mut result = Ok(());
    table.for_each_block(|block| {
        let flag = |is_set, name| if is_set { name } else { '-' };
        let permission = |bits, name| flag(block.permission.contains(bits), name);
        let attribute = |bits, name| flag(block.attribute.contains(bits), name);
        let (start, last) = (
            block.address.get(),
            (block.address + (block.size - 1)).get(),
        );
        result = result.and_then(|()| {
            writeln!(
                out,
                "0x{start:010x} - 0x{last:010x} ({:9} KB) {}{}{} {}{}{}{} [{}, {}] {:?}",
                block.size / KIB,
                permission(Permission::USER_READ, 'r'),
                permission(Permission::USER_WRITE, 'w'),
                permission(Permission::USER_EXECUTE, 'x'),
                attribute(Attribute::LOCKED, 'L'),
                attribute(Attribute::IPC_LOCKED, 'I'),
                attribute(Attribute::DEVICE_SHARED, 'D'),
                attribute(Attribute::UNCACHED, 'U'),
                block.ipc_lock_count,
                block.device_use_count,
                block.state.user_state(),
            )
        });
    });
    result
}

#[doc(alias = "DumpPageTable")]
fn print_mappings(out: &mut dyn Write, table: &Table) -> fmt::Result {
    let mut result = Ok(());
    table.for_each_mapping(&table.address_space(), |address, physical, size| {
        let (start, last) = (address.get(), (address + (size - 1)).get());
        let physical = physical.get();
        result = result.and_then(|()| writeln!(out, "{start:016x} - {last:016x}: {physical:#x}"));
    });
    result
}

/// A part of the time in tenths of a percent.
struct Share(u64);

impl Display for Share {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:3}.{}%", self.0 / 10, self.0 % 10)
    }
}

#[doc(alias = "DumpKernelCpuUtilization", alias = "DumpCpuUtilization")]
fn print_utilization(out: &mut dyn Write, argument: u64) -> fmt::Result {
    /// The priority with which this measures the others.
    const PRIORITY: Priority = Priority::new(3).expect("the priority exists");

    writeln!(out, "Dump Cpu Utilization")?;
    let this = control::current().key();
    let old_priority = {
        let mut scheduler = sched::lock();
        let old = scheduler.base_priority(this);
        scheduler.set_base_priority(this, PRIORITY);
        old
    };
    let result = match argument {
        ALL => {
            let time = |process: &Process| process.control().cpu_time();
            measure(Process::slab().iter(), time, |process, share| {
                writeln!(out, "{share} {}", Name(process))
            })
        }
        _ => {
            let threads = Thread::slab().iter();
            let threads = threads.filter(|thread| match thread.process() {
                Some(process) => process.id() == argument,
                None => argument == KERNEL,
            });
            let time = |thread: &Thread| thread.control().cpu_time();
            measure(threads, time, |thread, share| {
                let (id, key) = (thread.id(), thread.key());
                let (priority, cores) = {
                    let scheduler = sched::lock();
                    let cores = scheduler.physical_core_mask(key).1;
                    (scheduler.priority(key).value(), cores.bits())
                };
                let owner = Owner(thread);
                writeln!(
                    out,
                    "tid={id:3} {share} pri={priority:2} af={cores:x} {owner}"
                )
            })
        }
    };
    sched::lock().set_base_priority(this, old_priority);
    result
}

/// Calls `print` with the part of the next second in which each object runs.
fn measure<T: Object>(
    objects: impl Iterator<Item = KRef<T>>,
    time: impl Fn(&T) -> i64,
    mut print: impl FnMut(&T, Share) -> fmt::Result,
) -> fmt::Result {
    const MAX_OBJECTS: usize = 80;

    // These are apart and the times are short, because the stack is small.
    let mut chosen = [const { None }; MAX_OBJECTS];
    let mut times = [0_u32; MAX_OBJECTS];
    interrupt::synchronize_cores(CoreMask::ALL);
    let start = timer::tick();
    for ((place, start), object) in chosen.iter_mut().zip(&mut times).zip(objects) {
        *start = time(&object) as u32;
        *place = Some(object);
    }
    thread::sleep(Timeout::At(timer::tick() + TICKS_PER_SECOND));
    interrupt::synchronize_cores(CoreMask::ALL);
    for (object, used) in chosen.iter().flatten().zip(&mut times) {
        *used = (time(object) as u32).wrapping_sub(*used);
    }
    let elapsed = (timer::tick() - start).max(1) as u64;
    let mut objects = chosen.iter().flatten().zip(times);
    objects.try_for_each(|(object, used)| print(object, Share(u64::from(used) * 1000 / elapsed)))
}

#[doc(alias = "DumpPort")]
fn print_ports(out: &mut dyn Write, process: &Process) -> fmt::Result {
    writeln!(out, "Dump Port {}", Name(process))?;
    for (handle, object) in handles(process) {
        let KernelObject::ServerPort(server) = object else {
            continue;
        };
        let port = server.parent();
        writeln!(
            out,
            "{}: Handle {:08x} Port={} Cur={} Max={}",
            Text(&port_name(port)),
            handle.0,
            port.index(),
            port.num_sessions(),
            port.max_sessions(),
        )?;
        for client in Process::slab().iter() {
            for (_, object) in handles(&client) {
                if let KernelObject::ClientSession(session) = object
                    && let session = session.parent()
                    && session.port().is_some_and(|of| of.is(port))
                {
                    writeln!(out, "    Session={} {}", session.index(), Name(&client))?;
                }
            }
        }
    }
    Ok(())
}

/// Reads the name of a port, which only exists as an address in the process that
/// has the other end.
fn port_name(port: &KRef<Port>) -> [u8; 8] {
    let has_client = |process: &KRef<Process>| {
        handles(process).any(|(_, object)| match object {
            KernelObject::ClientPort(client) => client.parent().is(port),
            _ => false,
        })
    };
    let process = Process::slab().iter().find(has_client);
    process
        .and_then(|process| backtrace::read(&process, ProcessAddress::new(port.name())))
        .unwrap_or_default()
}
