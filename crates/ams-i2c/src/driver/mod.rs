// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The driver for the controllers of the console.
//!
//! It needs no other service, except for the clocks and voltages that its user passes. So it also
//! works while the console starts.

mod buses;
mod controller;

use core::fmt;

use ams_dd::DeviceCode;
use ams_ddsf::{AccessMode, Session, SessionCount};
use ams_os::thread::sleep;
use ams_os::{ClearMode, InterruptEvent, Mutex, expect_success};
use ams_pcv::{Clock, ClockControl, Regulator, VoltageControl};
use ams_reg::Registers;
use ams_results::{Result, ddsf, i2c, sf};
use ams_tegra::i2c::I2c;
use ams_util::TimeSpan;

use crate::command_list::{Command, commands};
use crate::{Device, TransactionOption, device_code};

pub use buses::{BUSES, BusInfo, DeviceInfo};
use controller::Controller;

impl BusInfo {
    /// Returns whether the voltage regulators are on this bus.
    #[doc(alias = "IsPowerBus")]
    pub fn is_power_bus(&self) -> bool {
        self.device_code == device_code::I2C5
    }
}

/// The driver for all buses. `P` controls their clocks and voltages.
#[doc(alias = "I2cBusAccessorManager")]
pub struct Driver<R, P: VoltageControl> {
    power: P,
    buses: [Bus<R, P::Regulator>; BUSES.len()],
}

#[doc(alias = "I2cBusAccessor")]
struct Bus<R, V> {
    info: &'static BusInfo,
    sessions: SessionCount,
    state: Mutex<BusState<R, V>>,
    /// Held for all transactions that belong together, with their retries.
    transaction_order: Mutex<()>,
}

struct BusState<R, V> {
    registers: R,
    /// There only is something while a device is open.
    open: Option<OpenBus<V>>,
}

struct OpenBus<V> {
    interrupt: InterruptEvent,
    regulator: Option<V>,
}

impl<V: Regulator> OpenBus<V> {
    fn enable_voltage(&self) {
        if let Some(regulator) = &self.regulator {
            let was_enabled = regulator.is_enabled();
            // Upstream ignores the results of all changes to the voltage.
            let _ = regulator.set_enabled(true);
            if !was_enabled {
                sleep(TimeSpan::from_micros(560));
            }
        }
    }

    fn disable_voltage(&self) {
        if let Some(regulator) = &self.regulator {
            let _ = regulator.set_enabled(false);
        }
    }
}

impl<R: Registers<I2c>, P: ClockControl + VoltageControl> Driver<R, P> {
    /// Creates the driver from the registers of [`BUSES`], in the same order.
    pub fn new(power: P, registers: [R; BUSES.len()]) -> Self {
        let mut infos = BUSES.iter();
        let buses = registers.map(|registers| Bus {
            info: infos.next().expect("there are as many as registers"),
            sessions: SessionCount::new(),
            state: Mutex::new(BusState {
                registers,
                open: None,
            }),
            transaction_order: Mutex::new(()),
        });
        Self { power, buses }
    }

    /// Opens a device. The first one on a bus powers it on.
    ///
    /// Fails with [`DEVICE_CODE_NOT_FOUND`](ddsf::DEVICE_CODE_NOT_FOUND) if there is no such device.
    #[doc(alias = "OpenSession")]
    pub fn open_device(&self, code: DeviceCode) -> Result<DeviceSession<'_, R, P>> {
        let find = |bus: &'static BusInfo| bus.devices.iter().find(|info| info.device_code == code);
        let (bus, info) = self
            .buses
            .iter()
            .find_map(|bus| Some((bus, find(bus.info)?)))
            .ok_or(ddsf::DEVICE_CODE_NOT_FOUND)?;
        let device = BusDevice {
            power: &self.power,
            bus,
            address: info.address,
        };
        Ok(DeviceSession {
            session: Session::open(device, AccessMode::READ_WRITE)?,
            retry_policy: Mutex::new(RetryPolicy {
                max_count: 3,
                interval: TimeSpan::from_millis(5),
            }),
        })
    }

    /// Turns off the clocks and voltages of all open buses but the power bus, before the console
    /// sleeps. Upstream has nothing to do for the power bus.
    #[doc(alias = "SuspendBus")]
    pub fn suspend_buses(&self) {
        self.for_open_buses(false, |controller, open| {
            let clock = self.power.open_clock(controller.info.device_code);
            expect_success(clock).disable();
            open.disable_voltage();
        });
    }

    /// Reverses [`Self::suspend_buses`].
    #[doc(alias = "ResumeBus")]
    pub fn resume_buses(&self) {
        self.for_open_buses(false, |controller, open| {
            open.enable_voltage();
            controller.configure();
        });
    }

    /// Prepares the power bus after the console slept, which is necessary before
    /// [`Self::resume_buses`].
    #[doc(alias = "ResumePowerBus")]
    pub fn resume_power_bus(&self) {
        self.for_open_buses(true, |controller, _| controller.configure());
    }

    fn for_open_buses(
        &self,
        is_power_bus: bool,
        action: impl Fn(Controller<'_, R, P>, &OpenBus<P::Regulator>),
    ) {
        for bus in &self.buses {
            if bus.info.is_power_bus() == is_power_bus {
                let state = bus.state.lock();
                if let Some(open) = &state.open {
                    action(bus.controller(&state.registers, open, &self.power), open);
                }
            }
        }
    }
}

impl<R, P: VoltageControl> fmt::Debug for Driver<R, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Driver").finish_non_exhaustive()
    }
}

impl<R, V> Bus<R, V> {
    fn controller<'a, P>(
        &self,
        registers: &'a R,
        open: &'a OpenBus<V>,
        power: &'a P,
    ) -> Controller<'a, R, P> {
        Controller {
            info: self.info,
            registers,
            interrupt: &open.interrupt,
            power,
        }
    }
}

struct BusDevice<'a, R, P: VoltageControl> {
    power: &'a P,
    bus: &'a Bus<R, P::Regulator>,
    address: u8,
}

/// The devices of a bus share the count of sessions, because only the whole bus has power.
impl<R: Registers<I2c>, P: ClockControl + VoltageControl> ams_ddsf::Device for BusDevice<'_, R, P> {
    fn sessions(&self) -> &SessionCount {
        &self.bus.sessions
    }

    fn power_on(&self) -> Result {
        let bus = self.bus;
        let state = &mut *bus.state.lock();
        let interrupt = InterruptEvent::new(bus.info.interrupt, ClearMode::Manual);
        interrupt.clear();
        let regulator = if bus.info.is_power_bus() {
            None
        } else {
            match self.power.open_regulator(bus.info.device_code) {
                Err(ddsf::DEVICE_CODE_NOT_FOUND) => None,
                regulator => Some(regulator?),
            }
        };
        if let Some(regulator) = &regulator {
            let _ = regulator.set_voltage(2_900_000);
        }
        let open = state.open.insert(OpenBus {
            interrupt,
            regulator,
        });
        bus.controller(&state.registers, open, self.power)
            .configure();
        open.enable_voltage();
        Ok(())
    }

    fn power_off(&self) {
        if let Some(open) = self.bus.state.lock().open.take() {
            open.disable_voltage();
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct RetryPolicy {
    max_count: i32,
    interval: TimeSpan,
}

/// An open device of a [`Driver`].
#[doc(alias = "I2cSessionImpl")]
pub struct DeviceSession<'a, R: Registers<I2c>, P: ClockControl + VoltageControl> {
    session: Session<BusDevice<'a, R, P>>,
    retry_policy: Mutex<RetryPolicy>,
}

impl<R: Registers<I2c>, P: ClockControl + VoltageControl> DeviceSession<'_, R, P> {
    /// Runs a transaction again while the device does not answer in time.
    #[doc(alias = "ExecuteTransactionWithRetry")]
    fn transact(&self, mut transaction: impl FnMut(&Controller<'_, R, P>, u8) -> Result) -> Result {
        let device = self.session.device();
        let policy = *self.retry_policy.lock();
        let mut retry_count = 0;
        loop {
            let result = {
                let state = device.bus.state.lock();
                let open = state.open.as_ref().expect("the session keeps the bus open");
                let controller = device.bus.controller(&state.registers, open, device.power);
                transaction(&controller, device.address)
            };
            if result != Err(i2c::TIMEOUT) {
                return result;
            }
            retry_count += 1;
            if retry_count > policy.max_count {
                return Err(i2c::BUS_BUSY);
            }
            sleep(policy.interval);
        }
    }

    fn send_data(&self, data: &[u8], option: TransactionOption) -> Result {
        check_buffer(data)?;
        self.transact(|controller, address| controller.send(address, data, option))
    }

    fn receive_data(&self, buffer: &mut [u8], option: TransactionOption) -> Result {
        check_buffer(buffer)?;
        self.transact(|controller, address| controller.receive(address, buffer, option))
    }
}

fn check_buffer(buffer: &[u8]) -> Result {
    match buffer {
        [] => Err(sf::PRECONDITION_VIOLATION),
        _ => Ok(()),
    }
}

/// Transactions fail with [`PRECONDITION_VIOLATION`](sf::PRECONDITION_VIOLATION) if a buffer is
/// empty or if a list of commands does not fit its buffers.
impl<R: Registers<I2c>, P: ClockControl + VoltageControl> Device for DeviceSession<'_, R, P> {
    fn send(&self, data: &[u8], option: TransactionOption) -> Result {
        let _order = self.session.device().bus.transaction_order.lock();
        self.send_data(data, option)
    }

    fn receive(&self, buffer: &mut [u8], option: TransactionOption) -> Result {
        let _order = self.session.device().bus.transaction_order.lock();
        self.receive_data(buffer, option)
    }

    fn execute_command_list(&self, mut buffer: &mut [u8], list: &[u8]) -> Result {
        check_buffer(buffer)?;
        check_buffer(list)?;
        let _order = self.session.device().bus.transaction_order.lock();
        for command in commands(list) {
            match command? {
                Command::Send(option, data) => self.send_data(data, option)?,
                Command::Receive(option, size) => {
                    let target = buffer.split_off_mut(..size);
                    self.receive_data(target.ok_or(sf::PRECONDITION_VIOLATION)?, option)?;
                }
                Command::Sleep(microseconds) => sleep(TimeSpan::from_micros(microseconds.into())),
            }
        }
        Ok(())
    }

    fn set_retry_policy(&self, max_retry_count: i32, retry_interval_us: i32) {
        *self.retry_policy.lock() = RetryPolicy {
            max_count: max_retry_count,
            interval: TimeSpan::from_micros(retry_interval_us.into()),
        };
    }
}

impl<R: Registers<I2c>, P: ClockControl + VoltageControl> fmt::Debug for DeviceSession<'_, R, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceSession")
            .field("bus", &self.session.device().bus.info.device_code)
            .field("address", &self.session.device().address)
            .finish_non_exhaustive()
    }
}

#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod console {
    use ams_pcv::{ClockControl, VoltageControl};
    use ams_reg::Mmio;
    use ams_tegra::i2c::I2c;

    use super::{BUSES, Driver};

    impl<P: ClockControl + VoltageControl> Driver<Mmio<I2c>, P> {
        /// Takes the controllers of this console.
        #[doc(alias = "i2c::driver::board::Initialize")]
        pub fn open(power: P) -> Self {
            // SAFETY: These are the I2C controllers, which do not access memory.
            let registers = BUSES.map(|bus| unsafe { ams_dd_user::map_registers(bus.registers) });
            Self::new(power, registers)
        }
    }
}
