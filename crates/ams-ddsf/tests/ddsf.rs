// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sessions, device codes and the event loop on simulated threads.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

use ams_ddsf::{
    AccessMode, Device, DeviceCode, DeviceMap, EventHandler, EventLoop, Session, SessionCount,
};
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_os::{ClearMode, InterruptEvent, MultiWaitHolder};
use ams_results::{ddsf, i2c};
use ams_svc_user::simulation::{raise_interrupt, run};

#[derive(Default)]
struct Chip<const EXCLUSIVE: bool> {
    sessions: SessionCount,
    is_broken: Cell<bool>,
    log: RefCell<Vec<&'static str>>,
}

impl<const EXCLUSIVE: bool> Device for &Chip<EXCLUSIVE> {
    const EXCLUSIVE_WRITE: bool = EXCLUSIVE;

    fn sessions(&self) -> &SessionCount {
        &self.sessions
    }

    fn power_on(&self) -> ams_results::Result {
        if self.is_broken.get() {
            return Err(i2c::NO_ACK);
        }
        self.log.borrow_mut().push("on");
        Ok(())
    }

    fn power_off(&self) {
        self.log.borrow_mut().push("off");
    }
}

#[test]
fn first_and_last_session_switch_the_device() {
    run(|| {
        let chip = Chip::<false>::default();
        let first = Session::open(&chip, AccessMode::READ).unwrap();
        let second = Session::open(&chip, AccessMode::READ_WRITE).unwrap();
        assert_eq!(*chip.log.borrow(), ["on"]);
        drop(first);
        assert!(chip.sessions.has_any());
        assert_eq!(*chip.log.borrow(), ["on"]);
        drop(second);
        assert!(!chip.sessions.has_any());
        assert_eq!(*chip.log.borrow(), ["on", "off"]);
    });
}

#[test]
fn device_that_does_not_start_has_no_session() {
    run(|| {
        let chip = Chip::<false>::default();
        chip.is_broken.set(true);
        let error = Session::open(&chip, AccessMode::READ).unwrap_err();
        assert_eq!(error, i2c::NO_ACK);
        assert!(!chip.sessions.has_any());
        assert!(chip.log.borrow().is_empty());
        chip.is_broken.set(false);
        assert!(Session::open(&chip, AccessMode::READ).is_ok());
    });
}

#[test]
fn exclusive_devices_have_one_writer() {
    run(|| {
        let chip = Chip::<true>::default();
        let _reader = Session::open(&chip, AccessMode::READ).unwrap();
        let writer = Session::open(&chip, AccessMode::WRITE).unwrap();
        let denied = Session::open(&chip, AccessMode::READ_WRITE).unwrap_err();
        assert_eq!(denied, ddsf::ACCESS_MODE_DENIED);
        // Only the mode of the new session counts.
        let shared = Session::open(&chip, AccessMode::WRITE_SHARED).unwrap();
        drop(writer);
        assert!(Session::open(&chip, AccessMode::WRITE).is_err());
        drop(shared);
        assert!(Session::open(&chip, AccessMode::WRITE).is_ok());

        let chip = Chip::<false>::default();
        let _writer = Session::open(&chip, AccessMode::WRITE).unwrap();
        assert!(Session::open(&chip, AccessMode::WRITE).is_ok());
    });
}

#[test]
fn access_needs_all_bits() {
    run(|| {
        let chip = Chip::<false>::default();
        let session = Session::open(&chip, AccessMode::READ).unwrap();
        assert_eq!(session.check_access(AccessMode::READ), Ok(()));
        for mode in [AccessMode::WRITE, AccessMode::READ_WRITE] {
            assert_eq!(session.check_access(mode), Err(ddsf::PERMISSION_DENIED));
        }
        let session = Session::open(&chip, AccessMode::empty()).unwrap();
        assert!(session.check_access(AccessMode::READ).is_err());
    });
}

#[test]
fn map_finds_devices() {
    let [a, b, c] = [1, 2, 3].map(DeviceCode::new);
    let map = DeviceMap::new([(a, 10), (b, 20), (a, 30)]);
    assert_eq!(map.find(a), Ok(&10));
    assert_eq!(map.find(c), Err(ddsf::DEVICE_CODE_NOT_FOUND));
    assert_eq!(map.find_by(|_, device| *device > 10), Ok(&20));
    assert_eq!(map.iter().map(|(code, _)| code.value()).sum::<u32>(), 4);
}

struct Counter {
    event: InterruptEvent,
    count: &'static AtomicU32,
}

impl EventHandler for Counter {
    fn event(&self) -> MultiWaitHolder<'_> {
        (&self.event).into()
    }

    fn handle_event(&self) {
        self.count.fetch_add(1, SeqCst);
        self.event.clear();
    }
}

#[test]
fn loop_calls_the_handler_of_the_event() {
    static LOOP: EventLoop = EventLoop::new();
    static THREAD: ThreadStorage<0x4000> = ThreadStorage::new();
    static COUNTS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

    run(|| {
        for round in 1..=2 {
            let options = ThreadOptions::new("handler", 9);
            let thread = THREAD.spawn(&options, || {
                let [first, second] = [0, 1].map(|index| Counter {
                    event: InterruptEvent::new(40 + index as i32, ClearMode::Manual),
                    count: &COUNTS[index],
                });
                LOOP.run(&[&first, &second]);
            });
            let thread = thread.unwrap();
            LOOP.wait_until_running();
            raise_interrupt(41);
            ams_os::thread::sleep(ams_util::TimeSpan::from_millis(1));
            raise_interrupt(41);
            ams_os::thread::sleep(ams_util::TimeSpan::from_millis(1));
            let counts = COUNTS.each_ref().map(|count| count.load(SeqCst));
            assert_eq!(counts, [0, 2 * round]);
            LOOP.request_stop();
            LOOP.wait_until_stopped();
            thread.join();
        }
    });
}
