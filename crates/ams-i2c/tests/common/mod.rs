// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A controller that logs what the driver does.

#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};

use ams_dd::DeviceCode;
use ams_i2c::driver::{BUSES, DeviceSession, Driver};
use ams_os::thread::{ThreadOptions, ThreadStorage, sleep};
use ams_pcv::{Clock, ClockControl, ClockHz, Regulator, VoltageControl};
use ams_reg::{Register, RegisterValue, Registers};
use ams_results::{Result, ddsf, i2c};
use ams_svc_user::simulation;
use ams_tegra::i2c::*;
use ams_util::TimeSpan;

/// How the controller behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    Normal,
    VoltageIsOn,
    NoRegulator,
    /// No device answers.
    NoAck,
    /// Something else uses the bus, and it stays taken.
    LostBus,
    NoInterrupt,
    /// Something else sometimes uses the bus, and the controller does not load its settings.
    LostBusSometimes,
    /// Devices sometimes do not answer, and the controller never clears the bus.
    NoAckSometimes,
    /// Only one word fits.
    SmallFifo,
    /// The FIFO never becomes empty.
    StuckFifo,
}

pub const SCENARIOS: [Scenario; 10] = [
    Scenario::Normal,
    Scenario::VoltageIsOn,
    Scenario::NoRegulator,
    Scenario::NoAck,
    Scenario::LostBus,
    Scenario::NoInterrupt,
    Scenario::LostBusSometimes,
    Scenario::NoAckSometimes,
    Scenario::SmallFifo,
    Scenario::StuckFifo,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Read(usize),
    Write(usize, u32),
    /// More than 100 microseconds without an access.
    Pause(u32),
    OpenRegulator(u32),
    SetVoltage(u32),
    EnableVoltage(bool),
    Reset(u32, bool),
    SetRate(u32, u32),
    DisableClock(u32),
    Result(u32),
}

struct State {
    registers: [u32; 0x40],
    status_reads: u32,
    data_reads: u32,
    last_event: i64,
    is_voltage_on: bool,
    log: Vec<Event>,
}

/// All buses, their clocks and their voltages in one.
#[derive(Clone, Copy)]
pub struct Model(&'static Shared);

struct Shared {
    scenario: Scenario,
    state: Mutex<State>,
}

pub type TestDriver = Driver<Model, Model>;
pub type TestDevice = DeviceSession<'static, Model, Model>;

impl Model {
    pub fn new(scenario: Scenario) -> Self {
        Self(shared(Shared {
            scenario,
            state: Mutex::new(State {
                registers: [0; 0x40],
                status_reads: 0,
                data_reads: 0,
                last_event: 0,
                is_voltage_on: scenario == Scenario::VoltageIsOn,
                log: Vec::new(),
            }),
        }))
    }

    pub fn driver(self) -> &'static TestDriver {
        shared(Driver::new(self, [self; BUSES.len()]))
    }

    pub fn log(self, event: Event) {
        let mut state = self.state();
        let now = simulation::now().as_micros();
        let pause = (now - state.last_event) / 100 * 100;
        if pause > 0 {
            state.log.push(Event::Pause(pause as u32));
        }
        state.last_event = now;
        state.log.push(event);
    }

    pub fn take_log(self) -> Vec<Event> {
        std::mem::take(&mut self.state().log)
    }

    /// Returns what was written to a register since the log was taken.
    pub fn take_writes(self, register: Register<I2c>) -> Vec<u32> {
        let log = self.take_log().into_iter();
        log.filter_map(|event| match event {
            Event::Write(offset, value) if offset == register.offset() => Some(value),
            _ => None,
        })
        .collect()
    }

    fn state(&self) -> MutexGuard<'static, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Registers<I2c> for Model {
    fn read<T: RegisterValue>(&self, register: Register<I2c, T>) -> T {
        self.log(Event::Read(register.offset()));
        simulation::advance(TimeSpan::from_micros(10));
        let scenario = self.0.scenario;
        let mut state = self.state();
        let flag = |is_set, bit: u32| u32::from(is_set) << bit;
        let value = match register.offset() {
            0x58 => flag(scenario == Scenario::NoAck, 2) | flag(scenario == Scenario::LostBus, 1),
            0x68 => {
                state.status_reads += 1;
                let reads = state.status_reads;
                match scenario {
                    Scenario::LostBusSometimes if reads % 5 == 0 => 1 << 2,
                    Scenario::NoAckSometimes if reads % 7 == 0 => 1 << 3,
                    _ => flag(reads % 3 == 0, 7),
                }
            }
            0x60 if scenario == Scenario::SmallFifo => 0x11,
            0x60 => 0x88,
            0x54 => {
                state.data_reads += 1;
                state.data_reads.wrapping_mul(0x0302_0100)
            }
            0x88 => flag(scenario != Scenario::LostBus, 0),
            offset => state.registers[offset / 4],
        };
        T::from_u32(value)
    }

    fn write<T: RegisterValue>(&self, register: Register<I2c, T>, value: T) {
        let (offset, value) = (register.offset(), value.low_u32());
        self.log(Event::Write(offset, value));
        // The controller clears these bits when it is done.
        let cleared = match (offset, self.0.scenario) {
            (0x5C, Scenario::StuckFifo) => 0,
            (0x8C, Scenario::LostBusSometimes) => 0,
            (0x84, Scenario::NoAckSometimes) => 0,
            (0x5C, _) => 3,
            (0x84 | 0x8C, _) => 1,
            _ => 0,
        };
        self.state().registers[offset / 4] = value & !cleared;
    }
}

pub struct Session(Model, u32);

impl ClockControl for Model {
    type Clock = Session;

    fn open_clock(&self, device: DeviceCode) -> Result<Session> {
        Ok(Session(*self, device.value()))
    }
}

impl Clock for Session {
    fn set_reset(&self, is_asserted: bool) {
        self.0.log(Event::Reset(self.1, is_asserted));
    }

    fn set_rate(&self, rate: ClockHz) {
        self.0.log(Event::SetRate(self.1, rate));
    }

    fn disable(&self) {
        self.0.log(Event::DisableClock(self.1));
    }
}

impl VoltageControl for Model {
    type Regulator = Session;

    fn open_regulator(&self, device: DeviceCode) -> Result<Session> {
        self.log(Event::OpenRegulator(device.value()));
        match self.0.scenario {
            Scenario::NoRegulator => Err(ddsf::DEVICE_CODE_NOT_FOUND),
            _ => Ok(Session(*self, device.value())),
        }
    }
}

impl Regulator for Session {
    fn is_enabled(&self) -> bool {
        self.0.state().is_voltage_on
    }

    fn set_enabled(&self, is_enabled: bool) -> Result {
        self.0.log(Event::EnableVoltage(is_enabled));
        self.0.state().is_voltage_on = is_enabled;
        Err(i2c::NO_ACK)
    }

    fn set_voltage(&self, microvolts: u32) -> Result {
        self.0.log(Event::SetVoltage(microvolts));
        Err(i2c::NO_ACK)
    }
}

/// Makes a value live forever, like a static.
pub fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

/// Runs a test while all controllers trigger interrupts all the time, except in one scenario.
pub fn with_model<T>(scenario: Scenario, test: impl FnOnce(Model) -> T) -> T {
    simulation::run(|| {
        let is_over: &'static AtomicBool = shared(AtomicBool::new(false));
        let storage = shared(ThreadStorage::<0x4000>::new());
        let interrupts = move || {
            while !is_over.load(Relaxed) {
                sleep(TimeSpan::from_micros(20));
                if scenario != Scenario::NoInterrupt {
                    for bus in &BUSES {
                        simulation::raise_interrupt(bus.interrupt);
                    }
                }
            }
        };
        let thread = storage.spawn(&ThreadOptions::new("interrupts", 5), interrupts);
        let result = test(Model::new(scenario));
        is_over.store(true, Relaxed);
        thread.unwrap().join();
        result
    })
}
