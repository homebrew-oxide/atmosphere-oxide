// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Waits for the USB transfers and keeps the screen and the buttons alive meanwhile.

use alloc::rc::Rc;
use alloc::string::String;
use core::cell::Cell;
use core::fmt::Write;
use core::time::Duration;

use ams_haze::{Error, HeapUsage, Stop, screen};
use nx::app::Services;
use nx::console::WindowConsole;
use nx::pad::{self, Pad};
use nx::services::applet::FocusState;
use nx::services::hid::{NpadButton, NpadStyleTag};
use nx::wait::{TimerType, UserTimer, Waiter, wait_objects};
use nx::{Horizon, debug_println};

const FRAME_DELAY: Duration = Duration::from_nanos(33_333_333);

pub struct Reactor<'a> {
    services: &'a Services,
    console: &'a mut WindowConsole<Horizon>,
    pad: Pad,
    timer: UserTimer,
    stop: Rc<Cell<Option<Stop>>>,
    heap: Rc<Cell<HeapUsage>>,
    shown: Option<HeapUsage>,
    /// Shown below the usual text.
    notice: String,
}

impl<'a> Reactor<'a> {
    pub fn new(
        services: &'a Services,
        console: &'a mut WindowConsole<Horizon>,
        stop: Rc<Cell<Option<Stop>>>,
    ) -> Self {
        if let Some(hid) = &services.hid
            && let Err(error) = pad::configure_input(hid, 1, NpadStyleTag::NPAD_STANDARD)
        {
            debug_println!("Failed to configure the pads: 0x{:x}", error.raw());
        }
        let timer = UserTimer::new(FRAME_DELAY, TimerType::Repeating);
        timer.start();
        Self {
            services,
            console,
            pad: Pad::any(),
            timer,
            stop,
            heap: Rc::default(),
            shown: None,
            notice: String::new(),
        }
    }

    pub fn follow_heap(&mut self, heap: Rc<Cell<HeapUsage>>) {
        self.heap = heap;
    }

    /// Fails once the program has to stop.
    pub fn check(&self) -> Result<(), Error> {
        self.stop
            .get()
            .map_or(Ok(()), |stop| Err(Error::Stop(stop)))
    }

    /// Waits for the object, and handles the frames until it is signaled.
    pub fn wait_for(&mut self, object: Waiter<'_>) -> Result<(), Error> {
        loop {
            self.check()?;
            match wait_objects(&[self.timer.waiter(), object], None) {
                Ok(0) => self.frame(),
                Ok(_) => return Ok(()),
                Err(error) => nx::sys::start::abort_with_result(error),
            }
        }
    }

    /// Keeps a message on the screen until the program has to stop.
    pub fn show_until_stopped(&mut self, notice: String) -> Stop {
        self.notice = notice;
        loop {
            if let Some(stop) = self.stop.get() {
                return stop;
            }
            match wait_objects(&[self.timer.waiter()], None) {
                Ok(_) => self.frame(),
                Err(error) => nx::sys::start::abort_with_result(error),
            }
        }
    }

    /// The screen is only redrawn when the heap usage changes, which keeps transfers fast.
    fn redraw(&mut self) {
        let heap = self.heap.get();
        if self.shown == Some(heap) {
            return;
        }
        self.shown = Some(heap);
        let is_applet_mode = crate::horizon::is_applet_mode(self.services.applet.as_ref());
        self.console.clear();
        let _ = self.console.write_str(&screen(heap, is_applet_mode));
        if !self.notice.is_empty() {
            let _ = writeln!(self.console, "\n{}", self.notice);
        }
        self.console.update();
    }

    fn frame(&mut self) {
        self.redraw();

        if let Some(hid) = &self.services.hid {
            self.pad.update(hid);
        }
        if self.pad.buttons_down().contains(NpadButton::PLUS) {
            self.stop.set(Some(Stop::Requested));
        }
        if let Some(applet) = &self.services.applet {
            if !applet.main_loop(|_| ()).unwrap_or(true) {
                self.stop.set(Some(Stop::Requested));
            }
            if applet.focus_state() == FocusState::BACKGROUND {
                self.stop.set(Some(Stop::FocusLost));
            }
        }
    }
}
