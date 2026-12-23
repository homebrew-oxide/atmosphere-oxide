// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Detection of cards through the pin of the slot.

use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::CardDetector;

/// The time that the pin of the SD card slot must be stable.
#[doc(alias = "SdCard0DebounceMilliSeconds")]
pub const SD_CARD_DEBOUNCE_MS: u32 = 128;

/// The events of a [`DeviceDetector`]. Each stays signaled until it is cleared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetectorEvent {
    /// The thread should end.
    ThreadEnd,
    /// The thread should go to sleep or wake up.
    RequestSleepWake,
    /// The thread did what [`Self::RequestSleepWake`] asked for.
    AcknowledgeSleepWake,
    /// The first state of the slot is known.
    Ready,
    /// The interrupt of the pin.
    Pin,
}

/// Threads, events and the pin that a [`DeviceDetector`] uses.
pub trait DetectorSystem {
    fn signal(&self, event: DetectorEvent);
    fn clear(&self, event: DetectorEvent);
    fn is_signaled(&self, event: DetectorEvent) -> bool;
    /// Waits for one of the events and returns it.
    fn wait_any(&self, events: &[DetectorEvent]) -> DetectorEvent;
    fn sleep_ms(&self, ms: u32);

    /// Starts a thread that calls [`DeviceDetector::run`].
    fn start_thread(&self);
    /// Waits until the thread has ended.
    fn join_thread(&self);

    /// Sets up the pin as an input whose interrupt reacts to both edges. The
    /// interrupt stays disabled.
    fn open_pin(&self, debounce_ms: u32);
    fn close_pin(&self);
    /// Returns whether the level of the pin says that there is a device.
    fn is_device_present(&self) -> bool;
    fn set_pin_interrupt_enabled(&self, enable: bool);
    fn clear_pin_interrupt_status(&self);
    /// Returns whether the pin woke up the console.
    fn is_wake_event_active(&self) -> bool;
}

/// Reacts to changes that a [`DeviceDetector`] finds.
#[doc(alias = "CallbackInfo")]
pub trait DetectionHandler {
    /// Runs before the other two and also if the state is the same as before.
    #[doc(alias = "DeviceDetectionEventCallback")]
    fn changed(&mut self) {}
    fn inserted(&mut self) {}
    fn removed(&mut self) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Initializing = 0,
    Awake = 1,
    Sleep = 2,
    Finalized = 3,
}

/// Watches the pin of a slot in a thread.
#[derive(Debug)]
pub struct DeviceDetector<S> {
    system: S,
    debounce_ms: u32,
    state: AtomicU8,
    was_inserted: AtomicBool,
    force_detection: AtomicBool,
}

impl<S: DetectorSystem> DeviceDetector<S> {
    pub const fn new(system: S, debounce_ms: u32) -> Self {
        Self {
            system,
            debounce_ms,
            state: AtomicU8::new(State::Finalized as u8),
            was_inserted: AtomicBool::new(false),
            force_detection: AtomicBool::new(false),
        }
    }

    pub const fn system(&self) -> &S {
        &self.system
    }

    /// The body of the thread.
    #[doc(alias = "DetectorThread")]
    pub fn run(&self, handler: &mut impl DetectionHandler) {
        let system = &self.system;
        system.open_pin(self.debounce_ms);
        system.sleep_ms(self.debounce_ms);
        self.was_inserted
            .store(system.is_device_present(), Ordering::Release);
        self.set_state(State::Awake);
        system.signal(DetectorEvent::Ready);
        system.set_pin_interrupt_enabled(true);

        while let Some(is_changed) = self.wait_for_event() {
            if !is_changed {
                continue;
            }
            handler.changed();

            system.clear(DetectorEvent::Pin);
            system.clear_pin_interrupt_status();
            system.set_pin_interrupt_enabled(true);

            // Two edges can come as one event, so present to present means that
            // the device was replaced.
            let is_inserted = system.is_device_present();
            if self.was_inserted.load(Ordering::Acquire) {
                handler.removed();
            }
            if is_inserted {
                handler.inserted();
            }
            self.was_inserted.store(is_inserted, Ordering::Release);
        }

        system.clear(DetectorEvent::ThreadEnd);
        self.set_state(State::Finalized);
        system.set_pin_interrupt_enabled(false);
        system.close_pin();
    }

    /// Returns whether the device may have changed, or `None` at the end of the
    /// thread.
    fn wait_for_event(&self) -> Option<bool> {
        use DetectorEvent::{AcknowledgeSleepWake, Pin, RequestSleepWake, ThreadEnd};

        let system = &self.system;
        match system.wait_any(&[ThreadEnd, RequestSleepWake, Pin]) {
            ThreadEnd => return None,
            RequestSleepWake => {}
            _ => return Some(true),
        }

        system.clear(RequestSleepWake);
        self.set_state(State::Sleep);
        system.signal(AcknowledgeSleepWake);

        // The pin must not wake the thread during sleep.
        let event = system.wait_any(&[ThreadEnd, RequestSleepWake]);
        system.clear(RequestSleepWake);
        self.set_state(State::Awake);
        system.signal(AcknowledgeSleepWake);
        if event == ThreadEnd {
            return None;
        }

        Some(
            self.force_detection.load(Ordering::Acquire)
                || system.is_wake_event_active()
                || system.is_signaled(Pin)
                || self.was_inserted.load(Ordering::Acquire) != system.is_device_present(),
        )
    }

    fn set_state(&self, state: State) {
        self.state.store(state as u8, Ordering::Release);
    }

    fn has_state(&self, state: State) -> bool {
        self.state.load(Ordering::Acquire) == state as u8
    }

    fn request_sleep_wake(&self) {
        self.system.signal(DetectorEvent::RequestSleepWake);
        self.system.wait_any(&[DetectorEvent::AcknowledgeSleepWake]);
        self.system.clear(DetectorEvent::AcknowledgeSleepWake);
    }
}

impl<S: DetectorSystem> CardDetector for DeviceDetector<S> {
    /// # Panics
    ///
    /// Panics if the detector is already initialized.
    fn initialize(&self) {
        assert!(self.has_state(State::Finalized));
        self.set_state(State::Initializing);
        for event in [
            DetectorEvent::ThreadEnd,
            DetectorEvent::RequestSleepWake,
            DetectorEvent::AcknowledgeSleepWake,
            DetectorEvent::Ready,
        ] {
            self.system.clear(event);
        }
        self.system.start_thread();
    }

    /// # Panics
    ///
    /// Panics if the detector is not initialized.
    fn finalize(&self) {
        assert!(!self.has_state(State::Finalized));
        self.system.signal(DetectorEvent::ThreadEnd);
        self.system.join_thread();
    }

    fn is_inserted(&self) -> bool {
        if self.has_state(State::Initializing) {
            self.system.wait_any(&[DetectorEvent::Ready]);
            return self.system.is_device_present();
        }
        if self.has_state(State::Awake) {
            self.system.is_device_present()
        } else {
            self.was_inserted.load(Ordering::Acquire)
        }
    }

    fn put_to_sleep(&self) {
        self.request_sleep_wake();
    }

    fn awaken(&self, force_detection: bool) {
        self.force_detection
            .store(force_detection, Ordering::Release);
        self.request_sleep_wake();
    }

    fn debounce_ms(&self) -> u32 {
        self.debounce_ms
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::vec::Vec;

    use super::*;

    /// Plays a list of events and pin levels.
    #[derive(Default)]
    struct Script {
        steps: RefCell<VecDeque<(DetectorEvent, bool)>>,
        is_present: Cell<bool>,
        signaled: RefCell<Vec<DetectorEvent>>,
        waits: RefCell<Vec<usize>>,
        is_open: Cell<bool>,
        slept: Cell<u32>,
        interrupt: Cell<bool>,
    }

    impl DetectorSystem for Script {
        fn signal(&self, event: DetectorEvent) {
            self.signaled.borrow_mut().push(event);
        }
        fn clear(&self, event: DetectorEvent) {
            self.signaled.borrow_mut().retain(|&other| other != event);
        }
        fn is_signaled(&self, event: DetectorEvent) -> bool {
            self.signaled.borrow().contains(&event)
        }
        fn wait_any(&self, events: &[DetectorEvent]) -> DetectorEvent {
            self.waits.borrow_mut().push(events.len());
            let (event, is_present) = self.steps.borrow_mut().pop_front().unwrap();
            assert!(events.contains(&event));
            self.is_present.set(is_present);
            event
        }
        fn sleep_ms(&self, ms: u32) {
            self.slept.set(self.slept.get() + ms);
        }
        fn start_thread(&self) {}
        fn join_thread(&self) {}
        fn open_pin(&self, _: u32) {
            self.is_open.set(true);
        }
        fn close_pin(&self) {
            self.is_open.set(false);
        }
        fn is_device_present(&self) -> bool {
            self.is_present.get()
        }
        fn set_pin_interrupt_enabled(&self, enable: bool) {
            self.interrupt.set(enable);
        }
        fn clear_pin_interrupt_status(&self) {}
        fn is_wake_event_active(&self) -> bool {
            false
        }
    }

    #[derive(Default)]
    struct Recorder(Vec<&'static str>);

    impl DetectionHandler for Recorder {
        fn changed(&mut self) {
            self.0.push("changed");
        }
        fn inserted(&mut self) {
            self.0.push("inserted");
        }
        fn removed(&mut self) {
            self.0.push("removed");
        }
    }

    fn play(
        is_present: bool,
        force: bool,
        steps: &[(DetectorEvent, bool)],
    ) -> (Vec<&'static str>, DeviceDetector<Script>) {
        let detector = DeviceDetector::new(Script::default(), SD_CARD_DEBOUNCE_MS);
        detector.system.is_present.set(is_present);
        detector.system.steps.borrow_mut().extend(steps);
        detector.force_detection.store(force, Ordering::Relaxed);
        detector.initialize();
        let mut recorder = Recorder::default();
        detector.run(&mut recorder);

        let system = detector.system();
        assert!(system.steps.borrow().is_empty());
        assert!(!system.is_open.get() && !system.interrupt.get());
        assert_eq!(system.slept.get(), 128);
        assert!(system.is_signaled(DetectorEvent::Ready));
        assert!(detector.has_state(State::Finalized));
        (recorder.0, detector)
    }

    use DetectorEvent::{Pin, RequestSleepWake, ThreadEnd};

    #[test]
    fn insertion_and_removal() {
        let (calls, detector) = play(
            false,
            false,
            &[(Pin, true), (Pin, false), (ThreadEnd, true)],
        );
        assert_eq!(calls, ["changed", "inserted", "changed", "removed"]);
        // After the end only the last known state counts.
        assert!(!detector.is_inserted());

        let (calls, _) = play(false, false, &[(Pin, false), (ThreadEnd, false)]);
        assert_eq!(calls, ["changed"]);
    }

    #[test]
    fn replacement() {
        let (calls, detector) = play(true, false, &[(Pin, true), (ThreadEnd, true)]);
        assert_eq!(calls, ["changed", "removed", "inserted"]);
        assert!(detector.is_inserted());
    }

    #[test]
    fn sleep() {
        let sleep = |is_present| {
            [
                (RequestSleepWake, true),
                (RequestSleepWake, is_present),
                (ThreadEnd, is_present),
            ]
        };
        let (calls, detector) = play(true, false, &sleep(true));
        assert!(calls.is_empty());
        // The pin is not watched during sleep.
        assert_eq!(*detector.system.waits.borrow(), [3, 2, 3]);

        assert_eq!(play(true, false, &sleep(false)).0, ["changed", "removed"]);
        assert_eq!(
            play(true, true, &sleep(true)).0,
            ["changed", "removed", "inserted"]
        );

        let (calls, _) = play(true, true, &[(RequestSleepWake, true), (ThreadEnd, true)]);
        assert!(calls.is_empty());
    }
}
