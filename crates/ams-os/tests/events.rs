// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Events, timers and waits for several objects, one step at a time.

mod common;

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst};

use ams_os::{
    ClearMode, Event, InterruptEvent, KernelEvent, MessageQueue, MultiWait, MultiWaitHolder,
    Semaphore, SystemEvent, TimerEvent, thread, try_wait_any, wait_any, wait_any_or_handles,
    wait_any_timeout,
};
use ams_svc_user::cancel_synchronization;
use ams_svc_user::simulation::{
    advance, is_waiting, now, open_handles, raise_interrupt, run, run_shuffled,
};
use ams_util::TimeSpan;

use common::{Log, join_all, ms, shared, spawn};

#[test]
fn event_clears_itself() {
    run(|| {
        let event = shared(Event::new(false, ClearMode::Auto));
        let count = shared(AtomicU32::new(0));
        let threads = [1, 2].map(|_| {
            spawn("waiter", 10, move || {
                event.wait();
                count.fetch_add(1, SeqCst);
            })
        });
        event.signal();
        assert_eq!(count.load(SeqCst), 1);
        event.signal();
        assert_eq!(count.load(SeqCst), 2);
        join_all(threads);
        assert!(!event.try_wait());
        event.signal();
        event.signal();
        assert!(event.try_wait());
        assert!(!event.wait_timeout(ms(3)));
        assert!(now() >= ms(3) && now() < ms(4));
    });
}

#[test]
fn event_wakes_everybody_even_if_cleared_at_once() {
    run(|| {
        let event = shared(Event::new(false, ClearMode::Manual));
        // They only run after the main thread has cleared the event again.
        let threads = [1, 2, 3].map(|_| spawn("waiter", 20, move || event.wait()));
        thread::sleep(ms(1));
        assert!(threads.iter().all(|thread| is_waiting(thread.handle())));
        event.signal();
        event.clear();
        join_all(threads);
        assert!(!event.try_wait());
        event.signal();
        assert!(event.try_wait() && event.try_wait() && event.wait_timeout(TimeSpan::ZERO));
    });
}

#[test]
fn timer_signals_at_its_time() {
    run(|| {
        let timer = TimerEvent::new(ClearMode::Auto);
        timer.start_one_shot(ms(5));
        assert!(!timer.try_wait());
        timer.wait();
        assert!(now() >= ms(5) && now() < ms(6));
        advance(ms(100));
        assert!(!timer.try_wait());

        let start = now();
        timer.start_periodic(ms(1), ms(10));
        for expected in [1, 11, 21] {
            timer.wait();
            let elapsed = now() - start;
            assert!(elapsed >= ms(expected) && elapsed < ms(expected + 1));
        }
        advance(ms(35));
        assert!(timer.try_wait());
        assert!(!timer.try_wait(), "missed periods do not add up");
        timer.stop();
        advance(ms(100));
        assert!(!timer.try_wait());
    });
}

#[test]
fn timer_can_change_while_threads_wait() {
    run(|| {
        for clear_mode in [ClearMode::Auto, ClearMode::Manual] {
            let timer = shared(TimerEvent::new(clear_mode));
            let start = now();
            let waiter = spawn("waiter", 10, move || {
                timer.wait();
                assert!(now() - start >= ms(2) && now() - start < ms(3));
            });
            timer.start_one_shot(ms(50));
            thread::sleep(ms(1));
            timer.start_one_shot(ms(1));
            waiter.join();

            timer.clear();
            let waiter = spawn("waiter", 10, move || timer.wait());
            timer.signal();
            waiter.join();
            assert_eq!(timer.try_wait(), clear_mode == ClearMode::Manual);
        }
    });
}

#[test]
fn kernel_event_moves_between_processes() {
    run(|| {
        let mut event = KernelEvent::create(ClearMode::Auto).unwrap();
        let handles = open_handles();
        assert!(!event.try_wait());
        event.signal();
        assert!(event.try_wait());
        assert!(!event.wait_timeout(ms(1)));

        let other = KernelEvent::from_handles(event.take_readable(), None, ClearMode::Auto);
        assert!(event.readable().is_none() && other.writable().is_none());
        let other = shared(other);
        let waiter = spawn("waiter", 10, move || other.wait());
        event.signal();
        waiter.join();
        event.signal();
        event.clear();
        assert!(!other.try_wait());
        drop(event);
        assert_eq!(open_handles(), handles - 1);
    });
}

#[test]
fn system_event_gives_its_ends_to_other_processes() {
    run(|| {
        let mut event = SystemEvent::create(ClearMode::Manual, true).unwrap();
        let (readable, writable) = (event.readable().unwrap(), event.writable().unwrap());
        ams_svc_user::signal_event(writable).unwrap();
        assert!(event.try_wait());
        ams_svc_user::clear_event(readable).unwrap();
        assert!(!event.try_wait());

        let taken = [event.take_readable(), event.take_writable()].map(|end| end.unwrap().raw());
        assert_eq!(taken, [readable, writable]);
        assert_eq!((event.readable(), event.writable()), (None, None));

        let mut event = SystemEvent::create(ClearMode::Manual, false).unwrap();
        assert_eq!((event.readable(), event.writable()), (None, None));
        assert!(event.take_readable().is_none() && event.take_writable().is_none());
    });
}

#[test]
fn kernel_event_goes_to_one_thread_in_any_order() {
    for seed in 0..50 {
        run_shuffled(seed, || {
            let event = shared(SystemEvent::create(ClearMode::Auto, true).unwrap());
            let count = shared(AtomicU32::new(0));
            let threads = [1, 2, 3].map(|_| {
                spawn("waiter", 16, move || {
                    if event.wait_timeout(ms(10)) {
                        count.fetch_add(1, SeqCst);
                    }
                })
            });
            thread::sleep(ms(1));
            event.signal();
            join_all(threads);
            assert_eq!(count.load(SeqCst), 1);
        });
    }
}

#[test]
fn interrupt_event_waits_for_the_hardware() {
    run(|| {
        let event = shared(InterruptEvent::new(0x43, ClearMode::Manual));
        let waiter = spawn("waiter", 10, move || event.wait());
        assert!(!event.wait_timeout(ms(1)));
        raise_interrupt(0x43);
        waiter.join();
        assert!(event.try_wait());
        assert_eq!(wait_any(&mut [event.into()]), 0);
        event.clear();
        assert!(!event.try_wait());
    });
}

#[test]
fn wait_any_takes_the_first_signaled_object() {
    run(|| {
        let first = Event::new(false, ClearMode::Auto);
        let second = KernelEvent::create(ClearMode::Auto).unwrap();
        let third = Semaphore::new(0, 1);
        let mut holders = [
            MultiWaitHolder::from(&first),
            MultiWaitHolder::from(&second).with_user_data(5),
            MultiWaitHolder::from(&third),
        ];
        assert_eq!(try_wait_any(&mut holders), None);
        assert_eq!(wait_any_timeout(&mut holders, ms(3)), None);
        assert!(now() >= ms(3) && now() < ms(4));

        second.signal();
        assert_eq!(wait_any(&mut holders), 1);
        assert_eq!(holders[1].user_data(), 5);
        // A wait does not take the signal. Objects of the process come first, because the thread
        // sees them before it asks the kernel.
        third.release(1);
        assert_eq!(wait_any(&mut holders), 2);
        first.signal();
        assert_eq!(wait_any(&mut holders), 0);
        assert!(first.try_wait() && third.try_acquire() && second.try_wait());
        assert_eq!(try_wait_any(&mut holders), None);
    });
}

#[test]
fn handles_come_after_the_holders() {
    run(|| {
        let event = Event::new(false, ClearMode::Auto);
        let [first, second, third] =
            [(); 3].map(|()| shared(KernelEvent::create(ClearMode::Manual).unwrap()));
        let handles = [second, third].map(|event| event.readable().unwrap());
        let mut holders = [(&event).into(), first.into()];

        let signaler = spawn("signaler", 20, move || third.signal());
        assert_eq!(wait_any_or_handles(&mut holders, &handles), 3);
        signaler.join();
        assert_eq!(wait_any_or_handles(&mut [], &handles), 1);
        second.signal();
        assert_eq!(wait_any_or_handles(&mut holders, &handles), 2);
        first.signal();
        assert_eq!(wait_any_or_handles(&mut holders, &handles), 1);
        event.signal();
        assert_eq!(wait_any_or_handles(&mut holders, &handles), 0);
    });
}

#[test]
fn every_object_ends_a_wait() {
    type Trigger = fn(&'static Objects);
    struct Objects {
        event: Event,
        semaphore: Semaphore,
        full: MessageQueue<u32, 1>,
        empty: MessageQueue<u32, 1>,
        kernel: SystemEvent,
        manual: TimerEvent,
    }

    run(|| {
        let triggers: [Trigger; 6] = [
            |objects| objects.event.signal(),
            |objects| objects.semaphore.release(1),
            |objects| assert_eq!(objects.full.receive(), 1),
            |objects| objects.empty.send(2),
            |objects| objects.kernel.signal(),
            |objects| objects.manual.signal(),
        ];
        for (index, trigger) in triggers.into_iter().enumerate() {
            let objects = shared(Objects {
                event: Event::new(false, ClearMode::Auto),
                semaphore: Semaphore::new(0, 1),
                full: MessageQueue::new(),
                empty: MessageQueue::new(),
                kernel: SystemEvent::create(ClearMode::Auto, true).unwrap(),
                manual: TimerEvent::new(ClearMode::Manual),
            });
            objects.full.send(1);
            let result = shared(AtomicUsize::new(usize::MAX));
            let waiter = spawn("waiter", 10, move || {
                let mut holders = [
                    (&objects.event).into(),
                    (&objects.semaphore).into(),
                    objects.full.not_full(),
                    objects.empty.not_empty(),
                    (&objects.kernel).into(),
                    (&objects.manual).into(),
                ];
                result.store(wait_any(&mut holders), SeqCst);
            });
            assert!(is_waiting(waiter.handle()));
            trigger(objects);
            waiter.join();
            assert_eq!(result.load(SeqCst), index);
            // Nobody waits any more, so signals must not reach the old holders.
            triggers
                .into_iter()
                .enumerate()
                .filter(|&(other, _)| other != index)
                .for_each(|(_, trigger)| trigger(objects));
        }
    });
}

#[test]
fn wait_any_sees_the_end_of_a_thread() {
    run(|| {
        let go = shared(Event::new(false, ClearMode::Auto));
        let worker = spawn("worker", 10, move || go.wait());
        let mut holders = [MultiWaitHolder::from(&*worker)];
        assert_eq!(try_wait_any(&mut holders), None);
        go.signal();
        assert_eq!(try_wait_any(&mut holders), Some(0));
        worker.join();
    });
}

#[test]
fn wait_any_wakes_up_for_the_next_timer() {
    run(|| {
        let slow = TimerEvent::new(ClearMode::Auto);
        let fast = shared(TimerEvent::new(ClearMode::Auto));
        let event = Event::new(false, ClearMode::Auto);
        slow.start_one_shot(ms(20));
        fast.start_periodic(ms(8), ms(8));
        let mut holders = [(&event).into(), (&slow).into(), fast.into()];
        let mut wait = || {
            let index = wait_any_timeout(&mut holders, ms(9));
            (index, now().as_millis())
        };
        assert_eq!(wait(), (Some(2), 8));
        assert!(fast.try_wait());
        assert_eq!(wait(), (Some(2), 16));
        assert!(fast.try_wait());
        assert_eq!(wait(), (Some(1), 20));
        assert!(slow.try_wait());
        fast.stop();
        assert_eq!(wait(), (None, 29));

        // Another thread starts a timer that the wait already knows.
        let starter = spawn("starter", 20, move || fast.start_one_shot(ms(2)));
        assert_eq!(wait(), (Some(2), 31));
        starter.join();
    });
}

#[test]
fn stray_cancellation_does_not_end_a_wait() {
    run(|| {
        let event = shared(Event::new(false, ClearMode::Auto));
        let waiter = spawn("waiter", 10, move || {
            assert_eq!(wait_any_timeout(&mut [event.into()], ms(10)), None);
            assert!(now() >= ms(10));
        });
        cancel_synchronization(waiter.handle()).unwrap();
        assert!(is_waiting(waiter.handle()));
        waiter.join();
    });
}

#[test]
fn several_threads_wait_for_one_object() {
    run(|| {
        let event = shared(Event::new(false, ClearMode::Auto));
        let never = shared(Event::new(false, ClearMode::Auto));
        let log = shared(Log::new());
        let threads = [("low", 12), ("high", 10), ("middle", 11)].map(|(name, priority)| {
            spawn(name, priority, move || {
                assert_eq!(wait_any(&mut [never.into(), event.into()]), 1);
                log.add(name);
            })
        });
        event.signal();
        join_all(threads);
        assert_eq!(log.take().len(), 3);
    });
}

#[test]
fn multi_wait_loses_no_signal_in_any_order() {
    for seed in 0..200 {
        run_shuffled(seed, || {
            let event = shared(Event::new(false, ClearMode::Auto));
            let queue = shared(MessageQueue::<u32, 2>::new());
            let kernel = shared(KernelEvent::create(ClearMode::Auto).unwrap());
            let semaphore = shared(Semaphore::new(0, 10));
            let threads = [
                spawn("event", 16, move || event.signal()),
                spawn("queue", 16, move || {
                    (0..4).for_each(|value| queue.send(value))
                }),
                spawn("kernel", 16, move || kernel.signal()),
                spawn("semaphore", 16, move || {
                    (0..3).for_each(|_| semaphore.release(1));
                }),
            ];
            let mut holders = [
                event.into(),
                queue.not_empty(),
                kernel.into(),
                semaphore.into(),
            ];
            let mut counts = [0; 4];
            while counts != [1, 4, 1, 3] {
                let index = wait_any_timeout(&mut holders, ms(1000)).expect("a lost signal");
                let is_taken = match index {
                    0 => event.try_wait(),
                    1 => queue.try_receive() == Some(counts[1]),
                    2 => kernel.try_wait(),
                    _ => semaphore.try_acquire(),
                };
                assert!(is_taken);
                counts[index] += 1;
            }
            join_all(threads);
        });
    }
}

#[test]
fn multi_wait_keeps_the_order_of_its_holders() {
    run(|| {
        let events = [(); 4].map(|()| Event::new(true, ClearMode::Manual));
        let mut multi_wait = MultiWait::<4>::new();
        for (index, event) in events.iter().enumerate() {
            multi_wait.link(MultiWaitHolder::from(event).with_user_data(index));
        }
        assert_eq!(wait_any(&mut multi_wait), 0);
        assert_eq!(multi_wait.unlink(1).user_data(), 1);
        events[0].clear();
        assert_eq!(wait_any(&mut multi_wait), 1);
        assert_eq!(multi_wait[1].user_data(), 2);

        let mut other = MultiWait::<8>::new();
        other.link(&events[1]);
        other.append(&mut multi_wait);
        assert!(multi_wait.is_empty());
        let order: Vec<_> = other.iter().map(MultiWaitHolder::user_data).collect();
        assert_eq!(order, [0, 0, 2, 3]);
        other.clear();
        assert!(other.is_empty());
    });
}

#[test]
#[should_panic(expected = "nothing to wait for")]
fn wait_any_needs_an_object() {
    run(|| wait_any(&mut []));
}
