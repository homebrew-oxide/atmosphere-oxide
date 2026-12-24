// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_os::thread::{JoinHandle, ThreadStorage};
use ams_os::{ClearMode, ConditionVariable, Event, Mutex, MutexGuard, system_tick};
use ams_results::Result;
use ams_results::htclow::DRIVER_OPENED;

use crate::control::{Control, DeviceInfo, State as ControlState};
use crate::driver::Driver;
use crate::mux::Mux;
use crate::packet::{HEADER_SIZE, MAX_BODY_SIZE};
use crate::signals::Signals;
use crate::types::DriverType;

/// The threads do little, but their drivers call services.
const STACK_SIZE: usize = 0x2000;

/// The buffers and stacks of a [`Manager`]. It is separate, because all of it is zero at the start.
pub struct ManagerMemory {
    pub(crate) receive_buffer: Mutex<[u8; MAX_BODY_SIZE]>,
    pub(crate) send_buffer: Mutex<[u8; HEADER_SIZE + MAX_BODY_SIZE]>,
    pub(crate) listen_thread: ThreadStorage<STACK_SIZE>,
    pub(crate) send_thread: ThreadStorage<STACK_SIZE>,
}

impl ManagerMemory {
    /// This is for a `static`. It is too large for a stack.
    #[expect(clippy::large_unopt_stack_frames, clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            receive_buffer: Mutex::new([0; _]),
            send_buffer: Mutex::new([0; _]),
            listen_thread: ThreadStorage::new(),
            send_thread: ThreadStorage::new(),
        }
    }
}

impl fmt::Debug for ManagerMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManagerMemory").finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub(crate) struct State {
    pub control: Control,
    pub mux: Mux,
}

#[derive(Default)]
struct OpenDriver {
    driver: Option<&'static dyn Driver>,
    /// Runs while the console is awake.
    listener: Option<JoinHandle>,
}

/// The connection to a computer and the channels on it. A program has one in a `static`.
///
/// It connects as long as a driver is open and the console is awake. See [`Channel`] for how to
/// send and receive data.
///
/// [`Channel`]: crate::Channel
#[doc(alias = "HtclowManager")]
#[doc(alias = "HtclowManagerImpl")]
#[doc(alias = "HtclowManagerHolder")]
pub struct Manager {
    state: Mutex<State>,
    /// Notified when the state of the connection changes.
    changed: ConditionVariable,
    pub(crate) signals: Signals,
    open_driver: Mutex<OpenDriver>,
    pub(crate) memory: &'static ManagerMemory,
    /// The listener must end.
    pub(crate) cancel: Event,
    /// The current connection must end.
    pub(crate) end: Event,
}

impl Manager {
    pub const fn new(memory: &'static ManagerMemory) -> Self {
        Self {
            state: Mutex::new(State {
                control: Control::new(),
                mux: Mux::new(),
            }),
            changed: ConditionVariable::new(),
            signals: Signals::new(),
            open_driver: Mutex::new(OpenDriver {
                driver: None,
                listener: None,
            }),
            memory,
            cancel: Event::new(false, ClearMode::Manual),
            end: Event::new(false, ClearMode::Manual),
        }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock()
    }

    /// Calls `f` with the locked state, and wakes up those that wait for a change of the
    /// connection.
    pub(crate) fn update<R>(&self, f: impl FnOnce(&mut State, &Signals) -> R) -> R {
        let mut state = self.lock();
        let before = state.mux.machine.state();
        let result = f(&mut state, &self.signals);
        if state.mux.machine.state() != before {
            self.changed.notify_all();
        }
        result
    }

    /// Opens a driver and waits for computers. They see `device` as the description of the console.
    ///
    /// # Errors
    ///
    /// [`DRIVER_OPENED`] if there is a driver already, or the errors of the driver.
    pub fn open_driver(&'static self, driver: &'static dyn Driver, device: &DeviceInfo) -> Result {
        let mut open = self.open_driver.lock();
        if open.driver.is_some() {
            return Err(DRIVER_OPENED);
        }
        driver.open(device)?;
        self.update(|state, _| {
            state.control.seed(system_tick().0 as u64);
            state.control.set_device(*device);
            state.control.set_driver_type(driver.driver_type());
        });
        *open = OpenDriver {
            driver: Some(driver),
            listener: Some(self.start_listener(driver)),
        };
        Ok(())
    }

    /// Ends the connection without telling the computer, and closes the driver.
    pub fn close_driver(&self) {
        let mut open = self.open_driver.lock();
        if let Some(driver) = open.driver {
            self.stop_listener(&mut open);
            driver.close();
            open.driver = None;
            self.update(|state, _| state.control.set_driver_type(DriverType::Unknown));
        }
    }

    fn stop_listener(&self, open: &mut OpenDriver) {
        if let (Some(driver), Some(listener)) = (open.driver, open.listener.take()) {
            self.cancel.signal();
            self.end.signal();
            driver.cancel();
            listener.join();
        }
    }

    /// Tells the computer that the connection ends, and waits until it is over. The driver waits
    /// for the next one.
    pub fn disconnect(&self) {
        let mut state = self.lock();
        let State { control, mux } = &mut *state;
        if control.begin_disconnect(mux, &self.signals) {
            self.wait_for_disconnect(&mut state);
        }
    }

    fn wait_for_disconnect(&self, state: &mut MutexGuard<'_, State>) {
        while !state.mux.machine.state().is_disconnected() {
            self.changed.wait(state);
        }
    }

    /// Gets ready for sleep. If the computer agrees, the channels stay connected, and the data in
    /// their buffers moves on after [`Self::resume`].
    pub fn suspend(&self) {
        {
            let mut state = self.lock();
            let State { control, mux } = &mut *state;
            if control.begin_suspend(mux, &self.signals) {
                while matches!(
                    state.mux.machine.state(),
                    ControlState::Ready | ControlState::SentSuspendFromTarget
                ) {
                    self.changed.wait(&mut state);
                }
            } else if control.begin_disconnect(mux, &self.signals) {
                self.wait_for_disconnect(&mut state);
            }
        }
        let mut open = self.open_driver.lock();
        self.stop_listener(&mut open);
        if let Some(driver) = open.driver {
            driver.suspend();
        }
    }

    /// Waits for computers again after sleep.
    pub fn resume(&'static self) {
        let mut open = self.open_driver.lock();
        if let Some(driver) = open.driver
            && open.listener.is_none()
        {
            let device = self.lock().control.device();
            driver.resume(&device);
            open.listener = Some(self.start_listener(driver));
        }
        drop(open);
        self.update(|State { control, mux }, signals| control.resume(mux, signals));
    }

    /// Tells the computer whether the console is awake.
    #[doc(alias = "NotifyAwake")]
    #[doc(alias = "NotifyAsleep")]
    pub fn notify_power_state(&self, is_awake: bool) {
        self.update(|State { control, mux }, signals| {
            control.notify_power_state(mux, signals, is_awake);
        });
    }

    #[doc(alias = "GetDriverType")]
    pub fn driver_type(&self) -> DriverType {
        self.lock().control.driver_type()
    }
}

impl fmt::Debug for Manager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Manager").finish_non_exhaustive()
    }
}
