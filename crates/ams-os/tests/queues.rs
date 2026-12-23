// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Message queues on the simulated kernel.

mod common;

use ams_os::{LightMessageQueue, MessageQueue, thread};
use ams_svc_user::simulation::{is_waiting, now, run, run_shuffled};

use common::{join_all, ms, shared, spawn};

macro_rules! queue_tests {
    ($name:ident, $queue:ident) => {
        mod $name {
            use super::*;

            #[test]
            fn keeps_the_order() {
                run(|| {
                    let queue = $queue::<u32, 3>::new();
                    assert_eq!(queue.try_receive(), None);
                    assert_eq!(queue.try_peek(), None);
                    // Go around the end of the storage a few times.
                    for round in 0..5 {
                        queue.send(round);
                        queue.send(round + 1);
                        queue.send_first(round + 2);
                        assert_eq!(queue.try_send(9), Err(9));
                        assert_eq!(queue.try_send_first(9), Err(9));
                        assert_eq!(queue.peek(), round + 2);
                        assert_eq!(queue.receive(), round + 2);
                        assert_eq!(queue.receive(), round);
                        assert_eq!(queue.try_send(round + 3), Ok(()));
                        assert_eq!(queue.receive(), round + 1);
                        assert_eq!(queue.receive(), round + 3);
                    }
                });
            }

            #[test]
            fn waits_for_messages_and_room() {
                run(|| {
                    let queue = shared($queue::<String, 1>::new());
                    assert_eq!(queue.receive_timeout(ms(2)), None);
                    assert_eq!(queue.peek_timeout(ms(2)), None);
                    assert!(now() >= ms(4) && now() < ms(5));
                    let receiver = spawn("receiver", 10, move || {
                        assert_eq!(queue.receive(), "first");
                    });
                    assert!(is_waiting(receiver.handle()));
                    queue.send("first".into());
                    receiver.join();

                    queue.send("second".into());
                    let start = now();
                    let result = queue.send_timeout("lost".into(), ms(2));
                    assert_eq!(result, Err("lost".into()));
                    assert!(now() - start >= ms(2));
                    let sender = spawn("sender", 10, move || queue.send("third".into()));
                    assert!(is_waiting(sender.handle()));
                    assert_eq!(queue.receive(), "second");
                    sender.join();
                    assert_eq!(queue.receive(), "third");
                });
            }

            #[test]
            fn passes_everything_once_in_any_order() {
                for seed in 0..60 {
                    run_shuffled(seed, || {
                        let numbers = shared($queue::<u32, 2>::new());
                        let sums = shared($queue::<u32, 4>::new());
                        let senders = [0, 10].map(|base| {
                            spawn("sender", 16, move || {
                                (base..base + 6).for_each(|number| numbers.send(number));
                            })
                        });
                        let receivers = [1, 2].map(|_| {
                            spawn("receiver", 16, move || {
                                sums.send((0..6).map(|_| numbers.receive()).sum());
                            })
                        });
                        join_all(senders);
                        join_all(receivers);
                        assert_eq!(sums.receive() + sums.receive(), 90);
                        assert_eq!(numbers.try_receive(), None);
                    });
                }
            }
        }
    };
}

queue_tests!(message_queue, MessageQueue);
queue_tests!(light_message_queue, LightMessageQueue);

#[test]
fn queue_drops_what_is_left() {
    let value = std::sync::Arc::new(());
    let queue = MessageQueue::<_, 4>::new();
    queue.send(value.clone());
    queue.send(value.clone());
    drop(queue.try_receive());
    drop(queue);
    assert_eq!(std::sync::Arc::strong_count(&value), 1);
    thread::yield_now();
}
