// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Threads, and how they share the cores.

use core::array;
use core::hint::spin_loop;
use core::sync::atomic::Ordering::SeqCst;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64};

use ams_svc_user::{
    Handle, ThreadActivity, current_processor_number, process_id, set_thread_activity,
    set_thread_core_mask, sleep_thread, system_tick, thread_context, thread_core_mask, thread_id,
};
use ams_test_harness::{case, check};

use crate::util::{MICROSECOND, MILLISECOND, NUM_CORES, PRIORITY, Thread, wait_until};

/// Less urgent than all others, but without a time slice.
const BACKGROUND_PRIORITY: i32 = 58;

/// The threads of this priority share the first cores.
const ROTATED_PRIORITY: i32 = 59;

/// Fills all registers with values made from `seed`, keeps them for some rounds, and returns whether
/// they still have the values.
#[allow(unsafe_code)]
#[unsafe(naked)]
extern "C" fn keep_registers(seed: u64, rounds: u64) -> bool {
    core::arch::naked_asm!(
        "stp x29, x30, [sp, #-0xA0]!",
        "stp x19, x20, [sp, #0x10]",
        "stp x21, x22, [sp, #0x20]",
        "stp x23, x24, [sp, #0x30]",
        "stp x25, x26, [sp, #0x40]",
        "stp x27, x28, [sp, #0x50]",
        "stp d8, d9, [sp, #0x60]",
        "stp d10, d11, [sp, #0x70]",
        "stp d12, d13, [sp, #0x80]",
        "stp d14, d15, [sp, #0x90]",
        ".irp n, 2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30",
        "add x\\n, x0, #\\n",
        ".endr",
        ".irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31",
        "dup v\\n\\().2d, x0",
        "ins v\\n\\().d[1], x30",
        "ins v\\n\\().b[0], w\\n",
        ".endr",
        "1:",
        "subs x1, x1, #1",
        "b.ne 1b",
        ".irp n, 2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30",
        "sub x\\n, x\\n, #\\n",
        "cmp x\\n, x0",
        "b.ne 2f",
        ".endr",
        "add x30, x0, #30",
        ".irp n, 2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30",
        "umov x1, v\\n\\().d[1]",
        "cmp x1, x30",
        "b.ne 2f",
        "add x2, x0, #\\n",
        "umov w1, v\\n\\().b[0]",
        "cmp w1, w2, uxtb",
        "b.ne 2f",
        ".endr",
        "2:",
        "cset w0, eq",
        "ldp x19, x20, [sp, #0x10]",
        "ldp x21, x22, [sp, #0x20]",
        "ldp x23, x24, [sp, #0x30]",
        "ldp x25, x26, [sp, #0x40]",
        "ldp x27, x28, [sp, #0x50]",
        "ldp d8, d9, [sp, #0x60]",
        "ldp d10, d11, [sp, #0x70]",
        "ldp d12, d13, [sp, #0x80]",
        "ldp d14, d15, [sp, #0x90]",
        "ldp x29, x30, [sp], #0xA0",
        "ret",
    )
}

fn sleeps() {
    for wanted in [100 * MICROSECOND, MILLISECOND, 20 * MILLISECOND] {
        let start = system_tick();
        sleep_thread(wanted);
        // A tick has 10000 / 192 nanoseconds.
        let slept = (system_tick() - start) * 10_000 / 192;
        check!(slept >= wanted);
        check!(slept < wanted + 100 * MILLISECOND);
    }
}

fn identifiers() {
    let own = thread_id(Handle::CURRENT_THREAD);
    check!(own.is_ok());
    let thread = Thread::new(0, PRIORITY, || ());
    check!(thread_id(thread.handle()) > own);
    check!(process_id(thread.handle()) == process_id(Handle::CURRENT_PROCESS));
    thread.run();
    thread.join();
}

fn urgent_threads_run_first() {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    static ORDER: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

    let core = current_processor_number() as usize;
    let threads = [50, 46, 48].map(|priority| {
        Thread::start(core, priority, move || {
            let index = NEXT.fetch_add(1, SeqCst) as usize;
            ORDER[index].store(priority as u32, SeqCst);
        })
    });
    check!(NEXT.load(SeqCst) == 0);
    threads.into_iter().for_each(Thread::join);
    check!(array::from_fn(|index| ORDER[index].load(SeqCst)) == [46, 48, 50]);
}

fn threads_run_on_their_core() {
    static SEEN: [AtomicU32; NUM_CORES] = [const { AtomicU32::new(u32::MAX) }; NUM_CORES];

    let threads: [_; NUM_CORES] = array::from_fn(|core| {
        Thread::start(core, PRIORITY, move || {
            SEEN[core].store(current_processor_number(), SeqCst);
        })
    });
    threads.into_iter().for_each(Thread::join);
    check!((0..NUM_CORES).all(|core| SEEN[core].load(SeqCst) == core as u32));
}

fn stacks_and_objects_come_back() {
    // More threads than the kernel has at once.
    for round in 0..2000 {
        Thread::start(round % NUM_CORES, PRIORITY - 1, || ()).join();
    }
}

fn threads_change_their_core() {
    static IS_WRONG: AtomicBool = AtomicBool::new(false);

    let threads: [_; NUM_CORES] = array::from_fn(|first| {
        Thread::start(first, PRIORITY, || {
            for round in 0..200 {
                let core = (round * 7 + 1) % NUM_CORES as u32;
                let result = set_thread_core_mask(Handle::CURRENT_THREAD, core as i32, 1 << core);
                if result.is_err() || current_processor_number() != core {
                    IS_WRONG.store(true, SeqCst);
                }
            }
        })
    });
    threads.into_iter().for_each(Thread::join);
    check!(!IS_WRONG.load(SeqCst));
}

/// What a thread does until the case is over.
struct Load {
    rounds: AtomicU64,
    is_wrong: AtomicBool,
    is_over: AtomicBool,
}

impl Load {
    const fn new() -> Self {
        Self {
            rounds: AtomicU64::new(0),
            is_wrong: AtomicBool::new(false),
            is_over: AtomicBool::new(false),
        }
    }

    /// Uses all registers. Without a break the thread never makes a call.
    fn run(&self, seed: u64, rounds: u64, pause: Option<i64>) {
        while !self.is_over.load(SeqCst) {
            if !keep_registers(seed, rounds) {
                self.is_wrong.store(true, SeqCst);
            }
            self.rounds.fetch_add(1, SeqCst);
            if let Some(pause) = pause {
                sleep_thread(pause);
            }
        }
    }

    fn end(&self) {
        self.is_over.store(true, SeqCst);
    }

    fn rounds(&self) -> u64 {
        self.rounds.load(SeqCst)
    }
}

fn registers_survive_preemption() {
    static LOADS: [Load; 3 * NUM_CORES] = [const { Load::new() }; 3 * NUM_CORES];

    let threads: [_; 3 * NUM_CORES] = array::from_fn(|index| {
        let seed = 0x1111_0000 * (index as u64 + 1);
        // Two threads of each core interrupt the third one at any instruction.
        let (priority, rounds, pause) = match index / NUM_CORES {
            0 => (BACKGROUND_PRIORITY, 20_000, None),
            1 => (40, 10, Some(200 * MICROSECOND)),
            _ => (42, 10, Some(200 * MICROSECOND)),
        };
        Thread::start(index % NUM_CORES, priority, move || {
            LOADS[index].run(seed, rounds, pause);
        })
    });
    sleep_thread(300 * MILLISECOND);
    check!(wait_until(|| LOADS.iter().all(|load| load.rounds() > 10)));
    LOADS.iter().for_each(Load::end);
    threads.into_iter().for_each(Thread::join);
    check!(!LOADS.iter().any(|load| load.is_wrong.load(SeqCst)));
}

fn threads_without_calls_share_a_core() {
    static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    static IS_OVER: AtomicBool = AtomicBool::new(false);

    let threads = [0, 1].map(|index: usize| {
        Thread::start(0, ROTATED_PRIORITY, move || {
            while !IS_OVER.load(SeqCst) {
                COUNTS[index].fetch_add(1, SeqCst);
                spin_loop();
            }
        })
    });
    let has_run = |count: &AtomicU64| count.load(SeqCst) > 1000;
    check!(wait_until(|| COUNTS.iter().all(has_run)));
    IS_OVER.store(true, SeqCst);
    threads.into_iter().for_each(Thread::join);
}

fn others_move_and_pause_a_thread() {
    static LOAD: Load = Load::new();

    let thread = Thread::start(0, BACKGROUND_PRIORITY, || {
        LOAD.run(0x5555_0000, 20_000, None)
    });
    let handle = thread.handle();
    for round in 0..100 {
        let core = round % NUM_CORES as i32;
        check!(set_thread_core_mask(handle, core, 1 << core).is_ok());
        check!(thread_core_mask(handle) == Ok((core, 1 << core)));
        sleep_thread(100 * MICROSECOND);
    }

    check!(thread_context(handle).is_err());
    check!(set_thread_activity(handle, ThreadActivity::PAUSED).is_ok());
    let rounds = LOAD.rounds();
    let context = thread_context(handle);
    check!(context.is_ok_and(|context| context.pc != 0 && context.sp != 0));
    sleep_thread(5 * MILLISECOND);
    check!(LOAD.rounds() == rounds);
    check!(set_thread_activity(handle, ThreadActivity::RUNNABLE).is_ok());
    check!(wait_until(|| LOAD.rounds() > rounds));

    LOAD.end();
    thread.join();
    check!(!LOAD.is_wrong.load(SeqCst));
}

pub fn run() {
    case("Threads sleep as long as they want", sleeps);
    case("Threads have identifiers", identifiers);
    case("Urgent threads run first", urgent_threads_run_first);
    case("Threads run on their core", threads_run_on_their_core);
    case(
        "Ended threads give everything back",
        stacks_and_objects_come_back,
    );
    case("Threads change their core", threads_change_their_core);
    case("Registers survive preemption", registers_survive_preemption);
    case(
        "Threads without calls share a core",
        threads_without_calls_share_a_core,
    );
    case(
        "Others move and pause a thread",
        others_move_and_pause_a_thread,
    );
}
