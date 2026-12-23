// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs the controller code against a model of the registers.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};

use ams_dd::DataCache;
use ams_reg::{Block, Register, RegisterValue, Registers};
use ams_results::{Error, Result, sdmmc};
use ams_sdmmc::registers::*;
use ams_sdmmc::{
    Buffer, BusPower, BusWidth, Command, Completion, Controller, Environment, HostController,
    Instance, InterruptEvent, Location, RemovedEvent, ResponseType, Soc, SpeedMode, Transfer,
    Wakeup, index,
};
use ams_tegra::clkrst::{self, ClkRst, Device};
use ams_tegra::{Switch, apb_misc, i2c, pinmux, pmc};
use ams_util::Timer;

const SDMMC1: u64 = 0x700B_0000;
const SDMMC4: u64 = 0x700B_0600;
const CLOCK_RESET: u64 = 0x6000_6000;
const GPIO: u64 = 0x6000_D000;
const APB_MISC: u64 = 0x7000_0000;
const I2C5: u64 = 0x7000_D000;
const PMC: u64 = 0x7000_E400;

const COMMAND_COMPLETE: u16 = 1 << 0;
const TRANSFER_COMPLETE: u16 = 1 << 1;
const DMA_INTERRUPT: u16 = 1 << 3;
const READ_READY: u16 = 1 << 5;
const ERROR_INTERRUPT: u16 = 1 << 15;

/// The registers that the driver uses, with the behavior that it relies on.
struct Machine {
    soc: Soc,
    base: u64,
    time: Cell<u32>,
    memory: RefCell<BTreeMap<u64, u8>>,
    /// Every write to a register.
    writes: RefCell<Vec<(u64, u32)>>,
    /// Register changes that happen at some time.
    events: RefCell<Vec<(u32, u64, u32)>>,
    /// The interrupt status after each of the next commands and DMA addresses.
    /// Without one the controller finishes right away.
    statuses: RefCell<VecDeque<u16>>,
    /// The number of tuning commands until the controller is done.
    tuning_commands: Cell<u32>,
    is_reset_stuck: Cell<bool>,
    regulator: Cell<u8>,
    cache_calls: RefCell<Vec<(&'static str, usize)>>,
    wakeups: RefCell<VecDeque<Wakeup>>,
    is_removed: Cell<bool>,
}

impl Machine {
    fn new(soc: Soc, base: u64) -> Self {
        let machine = Self {
            soc,
            base,
            time: Cell::new(u32::MAX - 1000),
            memory: RefCell::default(),
            writes: RefCell::default(),
            events: RefCell::default(),
            statuses: RefCell::default(),
            tuning_commands: Cell::new(0),
            is_reset_stuck: Cell::new(false),
            regulator: Cell::new(0x01),
            cache_calls: RefCell::default(),
            wakeups: RefCell::default(),
            is_removed: Cell::new(false),
        };
        machine.set(base, CAPABILITIES, 1 << 28);
        machine.set(base, AUTO_CAL_STATUS, 0x10);
        machine.set(base, PRESENT_STATE, 0xF << 20);
        machine
    }

    fn load(&self, address: u64, size: usize) -> u32 {
        let memory = self.memory.borrow();
        (0..size as u64).rev().fold(0, |value, i| {
            value << 8 | u32::from(*memory.get(&(address + i)).unwrap_or(&0))
        })
    }

    fn store(&self, address: u64, size: usize, value: u32) {
        let bytes = value.to_le_bytes().into_iter().take(size);
        self.memory.borrow_mut().extend((address..).zip(bytes));
    }

    fn get<B: Block, T: RegisterValue>(&self, base: u64, register: Register<B, T>) -> u32 {
        self.load(base + register.offset() as u64, size_of::<T>())
    }

    fn set<B: Block, T: RegisterValue>(&self, base: u64, register: Register<B, T>, value: u32) {
        self.store(base + register.offset() as u64, size_of::<T>(), value);
    }

    /// Changes a register of the controller after some time.
    fn set_later<T: RegisterValue>(&self, us: u32, register: Register<Sdmmc, T>, value: u32) {
        assert_eq!(size_of::<T>() % 2, 0);
        // Events write 16 bits, which is enough for all users.
        self.events.borrow_mut().push((
            self.time.get().wrapping_add(us),
            self.base + register.offset() as u64,
            value,
        ));
    }

    fn advance(&self, us: u32) {
        let now = self.time.get().wrapping_add(us);
        self.time.set(now);
        self.events.borrow_mut().retain(|&(time, address, value)| {
            let is_due = now.wrapping_sub(time) < u32::MAX / 2;
            if is_due {
                self.store(address, 2, value);
            }
            !is_due
        });
    }

    /// Returns the values that were written to a register of the controller.
    fn written<T: RegisterValue>(&self, register: Register<Sdmmc, T>) -> Vec<u32> {
        self.written_to(self.base + register.offset() as u64)
    }

    fn written_to(&self, address: u64) -> Vec<u32> {
        let writes = self.writes.borrow();
        let values = writes.iter().filter(|write| write.0 == address);
        values.map(|write| write.1).collect()
    }

    fn write(&self, address: u64, size: usize, value: u32) {
        self.writes.borrow_mut().push((address, value));
        if address & !0x1FF == self.base & !0x1FF {
            self.write_controller((address - self.base) as usize, size, value);
        } else if address & !0xFFF == CLOCK_RESET {
            self.write_clock_reset(address, value);
        } else if address & !0xFFF == GPIO {
            assert_eq!(address & 0x80, 0x80, "not a masked write");
            let old = self.load(address - 0x80, 4);
            let mask = value >> 8;
            self.store(address - 0x80, 4, old & !mask | value & mask);
        } else if address & !0xFFF == I2C5 && address < PMC {
            self.write_i2c(address, value);
        } else {
            self.store(address, size, value);
        }
    }

    fn write_controller(&self, offset: usize, size: usize, value: u32) {
        let address = self.base + offset as u64;
        if offset == SOFTWARE_RESET.offset() {
            if self.is_reset_stuck.get() {
                self.store(address, size, value);
            }
        } else if offset == NORMAL_INT_STATUS.offset() || offset == ERROR_INT_STATUS.offset() {
            self.store(address, size, self.load(address, size) & !value);
        } else if offset == CLOCK_CONTROL.offset() {
            self.store(address, size, value & !2 | (value & 1) << 1);
        } else if offset == VENDOR_DLLCAL_CFG.offset() {
            self.store(address, size, value & !(1 << 31));
        } else {
            self.store(address, size, value);
            if offset == COMMAND.offset() {
                self.run_command(value);
            } else if offset == UPPER_ADMA_ADDRESS.offset()
                && self.get(self.base, NORMAL_INT_ENABLE) != 0
            {
                self.finish(TRANSFER_COMPLETE);
            }
        }
    }

    fn run_command(&self, command: u32) {
        let control = self.get(self.base, HOST_CONTROL2);
        if control & 1 << 6 != 0 {
            self.finish(READ_READY);
            self.tuning_commands.set(self.tuning_commands.get() - 1);
            if self.tuning_commands.get() == 0 {
                self.set(self.base, HOST_CONTROL2, control & !(1 << 6) | 1 << 7);
            }
            return;
        }
        let has_data = command & 1 << 5 != 0;
        self.finish(if has_data {
            COMMAND_COMPLETE | TRANSFER_COMPLETE
        } else {
            COMMAND_COMPLETE
        });
    }

    fn finish(&self, default: u16) {
        let status = self.statuses.borrow_mut().pop_front().unwrap_or(default);
        let old = self.get(self.base, NORMAL_INT_STATUS);
        self.set(self.base, NORMAL_INT_STATUS, old | u32::from(status));
    }

    fn write_clock_reset(&self, address: u64, value: u32) {
        let offset = |register: Register<ClkRst>| CLOCK_RESET + register.offset() as u64;
        for device in [Device::SDMMC1, Device::LEGACY_TM] {
            let bank = device.bank();
            for (state, set, clear) in [
                (bank.reset(), bank.reset_set(), bank.reset_clear()),
                (bank.clock(), bank.clock_set(), bank.clock_clear()),
            ] {
                let old = self.get(CLOCK_RESET, state);
                if address == offset(set) {
                    return self.set(CLOCK_RESET, state, old | value);
                }
                if address == offset(clear) {
                    return self.set(CLOCK_RESET, state, old & !value);
                }
            }
        }
        let locked = if address == offset(clkrst::PLLC4_BASE) && value & 1 << 30 != 0 {
            1 << 27
        } else {
            0
        };
        self.store(address, 4, value | locked);
    }

    /// Has one device with one register.
    fn write_i2c(&self, address: u64, value: u32) {
        let offset = |register: Register<i2c::I2c>| I2C5 + register.offset() as u64;
        self.store(address, 4, value);
        if address == offset(i2c::CONFIG_LOAD) {
            self.store(address, 4, value & !1);
        }
        if address != offset(i2c::I2C_CNFG) || value & 1 << 9 == 0 {
            return;
        }

        let is_read = value & 1 << 6 != 0;
        let device = 0x3C << 1 | u32::from(is_read);
        assert_eq!(self.get(I2C5, i2c::I2C_CMD_ADDR0), device);
        let data = self.get(I2C5, i2c::I2C_CMD_DATA1);
        match (is_read, (value >> 1 & 7) + 1) {
            (true, 1) => self.set(I2C5, i2c::I2C_CMD_DATA1, self.regulator.get().into()),
            (false, 1) => assert_eq!(data, 0x27),
            (false, 2) => {
                assert_eq!(data & 0xFF, 0x27);
                self.regulator.set((data >> 8) as u8);
            }
            other => panic!("unexpected transfer {other:?}"),
        }
    }

    fn is_clock_enabled(&self, device: Device) -> bool {
        device
            .field()
            .get(self.get(CLOCK_RESET, device.bank().clock()))
            == Switch::Enable
    }

    fn is_in_reset(&self, device: Device) -> bool {
        device
            .field()
            .get(self.get(CLOCK_RESET, device.bank().reset()))
            == Switch::Enable
    }
}

struct Access<'a> {
    machine: &'a Machine,
    base: u64,
}

impl<B: Block> Registers<B> for Access<'_> {
    fn read<T: RegisterValue>(&self, register: Register<B, T>) -> T {
        T::from_u32(self.machine.get(self.base, register))
    }

    fn write<T: RegisterValue>(&self, register: Register<B, T>, value: T) {
        let address = self.base + register.offset() as u64;
        self.machine.write(address, size_of::<T>(), value.low_u32());
    }
}

impl Timer for Machine {
    fn now_us(&self) -> u32 {
        self.advance(50);
        self.time.get()
    }

    fn wait_us(&self, us: u32) {
        self.advance(us);
    }
}

impl DataCache for Machine {
    fn store(&self, buffer: &[u8]) {
        self.cache_calls.borrow_mut().push(("store", buffer.len()));
    }

    fn flush(&self, buffer: &[u8]) {
        self.cache_calls.borrow_mut().push(("flush", buffer.len()));
    }

    fn invalidate(&self, buffer: &mut [u8]) {
        self.cache_calls
            .borrow_mut()
            .push(("invalidate", buffer.len()));
    }
}

impl<'a> Environment for &'a Machine {
    type Registers<B: Block> = Access<'a>;

    fn registers<B: Block>(&self, location: Location<B>) -> Access<'a> {
        Access {
            machine: self,
            base: location.address(),
        }
    }

    fn soc(&self) -> Soc {
        self.soc
    }
}

/// A program with interrupts and addresses that the controller translates.
struct Process<'a>(&'a Machine);

impl Timer for Process<'_> {
    fn now_us(&self) -> u32 {
        self.0.now_us()
    }

    fn wait_us(&self, us: u32) {
        self.0.wait_us(us);
    }
}

impl DataCache for Process<'_> {
    fn store(&self, _: &[u8]) {}
    fn flush(&self, _: &[u8]) {}
    fn invalidate(&self, _: &mut [u8]) {}
}

impl<'a> Environment for Process<'a> {
    type Registers<B: Block> = Access<'a>;
    const USE_DEVICE_VIRTUAL_ADDRESS: bool = true;

    fn registers<B: Block>(&self, location: Location<B>) -> Access<'a> {
        self.0.registers(location)
    }

    fn soc(&self) -> Soc {
        self.0.soc
    }

    fn interrupt(&self) -> Option<&dyn InterruptEvent> {
        Some(self)
    }

    fn removed_event(&self) -> Option<&dyn RemovedEvent> {
        Some(self)
    }
}

impl InterruptEvent for Process<'_> {
    fn wait(&self, timeout_ms: u32) -> Wakeup {
        let signals = self.0.get(SDMMC4, NORMAL_SIGNAL_ENABLE);
        let enabled = self.0.get(SDMMC4, NORMAL_INT_ENABLE);
        assert!(signals != 0 && signals == enabled);
        let wakeup = self.0.wakeups.borrow_mut().pop_front();
        let wakeup = wakeup.unwrap_or(Wakeup::Interrupt);
        if wakeup == Wakeup::Timeout {
            self.0.advance(timeout_ms * 1000);
        }
        wakeup
    }

    fn clear(&self) {}
}

impl RemovedEvent for Process<'_> {
    fn is_signaled(&self) -> bool {
        self.0.is_removed.get()
    }

    fn clear(&self) {
        self.0.is_removed.set(false);
    }
}

fn start_emmc<E: Environment>(environment: E) -> Controller<E> {
    let mut controller = Controller::new(Instance::Sdmmc4, environment);
    controller.initialize();
    controller
        .startup(
            BusPower::V1_8,
            BusWidth::Bits8,
            SpeedMode::MmcLegacySpeed,
            false,
        )
        .unwrap();
    controller
}

fn start_sd_card(machine: &Machine) -> Controller<&Machine> {
    let mut controller = Controller::new(Instance::Sdmmc1, machine);
    controller.initialize();
    controller
        .startup(
            BusPower::V3_3,
            BusWidth::Bits1,
            SpeedMode::SdCardIdentification,
            false,
        )
        .unwrap();
    controller
}

const STATUS: Command = Command::new(index::SEND_STATUS, 0, ResponseType::R1);

#[derive(Clone)]
#[repr(align(64))]
struct Aligned<const N: usize>([u8; N]);

#[test]
fn instances() {
    let of = |instance: Instance| (instance.physical_address(), instance.interrupt_number());
    assert_eq!(of(Instance::Sdmmc1), (0x700B_0000, 46));
    assert_eq!(of(Instance::Sdmmc2), (0x700B_0200, 47));
    assert_eq!(of(Instance::Sdmmc4), (0x700B_0600, 63));
}

#[test]
fn emmc_startup() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = Controller::new(Instance::Sdmmc4, &machine);
    controller.initialize();
    controller
        .startup(
            BusPower::V1_8,
            BusWidth::Bits1,
            SpeedMode::MmcIdentification,
            false,
        )
        .unwrap();

    assert_eq!(machine.get(CLOCK_RESET, clkrst::PLLC4_BASE), 0x5800_6804);
    assert_eq!(
        machine.get(CLOCK_RESET, clkrst::CLK_SOURCE_SDMMC_LEGACY_TM),
        4 << 29 | 66
    );
    assert!(machine.is_clock_enabled(Device::LEGACY_TM));
    assert_eq!(machine.get(CLOCK_RESET, clkrst::CLK_SOURCE_SDMMC4), 30);
    assert!(machine.is_clock_enabled(Device::SDMMC4));
    assert!(!machine.is_in_reset(Device::SDMMC4));

    // The clock is divided by 66.
    assert_eq!(machine.get(SDMMC4, CLOCK_CONTROL), 0x2107);
    assert_eq!(controller.device_clock_khz(), 387);
    assert_eq!(machine.get(SDMMC4, POWER_CONTROL), 0x0B);
    assert_eq!(controller.bus_power(), BusPower::V1_8);
    assert_eq!(controller.bus_width(), BusWidth::Bits1);
    assert_eq!(machine.get(SDMMC4, HOST_CONTROL), 0);
    assert_eq!(machine.get(SDMMC4, HOST_CONTROL2), 0x3000);
    assert_eq!(machine.get(SDMMC4, TIMEOUT_CONTROL), 0xE);
    assert_eq!(machine.get(SDMMC4, VENDOR_CLOCK_CNTRL), 0x0800_0000);
    assert_eq!(machine.get(SDMMC4, IO_SPARE), 1 << 19);
    assert_eq!(machine.get(SDMMC4, SDMEMCOMPPADCTRL), 7);
    assert_eq!(machine.get(SDMMC4, AUTO_CAL_CONFIG), 0xA000_0505);
    assert_eq!(controller.internal_status(), Ok(()));
    assert!(!controller.supports_bus_power(BusPower::V3_3));
    assert!(controller.supports_bus_width(BusWidth::Bits8));

    controller.shutdown();
    assert_eq!(machine.get(SDMMC4, POWER_CONTROL) & 1, 0);
    assert_eq!(machine.get(SDMMC4, CLOCK_CONTROL) & 4, 0);
    assert!(machine.is_in_reset(Device::SDMMC4));
    assert!(!machine.is_clock_enabled(Device::SDMMC4));
}

#[test]
fn speed_modes() {
    let machine = Machine::new(Soc::Mariko, SDMMC4);
    let mut controller = start_emmc(&machine);
    let source = |machine: &Machine| machine.get(CLOCK_RESET, clkrst::CLK_SOURCE_SDMMC4);

    controller.set_speed_mode(SpeedMode::MmcHighSpeed).unwrap();
    assert_eq!(controller.device_clock_khz(), 51_000);
    assert_eq!(source(&machine), 14);
    assert_eq!(machine.get(SDMMC4, HOST_CONTROL), 0x24);

    controller.set_speed_mode(SpeedMode::MmcHs200).unwrap();
    assert_eq!(controller.device_clock_khz(), 199_680);
    assert_eq!(source(&machine), 1 << 29);
    assert_eq!(machine.get(SDMMC4, HOST_CONTROL2), 0x300B);
    assert_eq!(machine.get(SDMMC4, VENDOR_CLOCK_CNTRL), 0x0D0B_0000);

    // HS400 uses the result of the tuning for HS200.
    machine.set(SDMMC4, VENDOR_CLOCK_CNTRL, 0x0D22_0000);
    controller.save_tuning_status_for_hs400();
    controller.set_speed_mode(SpeedMode::MmcHighSpeed).unwrap();
    assert_eq!(machine.get(SDMMC4, VENDOR_CLOCK_CNTRL), 0x0D0B_0000);
    controller.set_speed_mode(SpeedMode::MmcHs400).unwrap();
    assert_eq!(machine.get(SDMMC4, VENDOR_CLOCK_CNTRL), 0x0D22_0000);
    assert_eq!(machine.get(SDMMC4, VENDOR_CAP_OVERRIDES), 40 << 8);
    assert_eq!(machine.get(SDMMC4, HOST_CONTROL2), 0x300D);
    assert_eq!(machine.written(VENDOR_DLLCAL_CFG), [1 << 31]);
    assert_eq!(controller.speed_mode(), SpeedMode::MmcHs400);
}

#[test]
fn sleep_keeps_the_settings() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = start_emmc(&machine);
    controller.set_speed_mode(SpeedMode::MmcHs200).unwrap();
    machine.set(SDMMC4, VENDOR_CLOCK_CNTRL, 0x0822_0000);
    controller.set_power_saving(true);
    let park = &apb_misc::GP_EMMC4_PAD_CFGPADCTRL;
    let park_mask = apb_misc::GP_EMMC4_PAD_CFGPADCTRL_MISC2PMC_EMMC4_ALL_PARK.mask();
    machine.set(APB_MISC, *park, u32::MAX);

    controller.put_to_sleep();
    controller.put_to_sleep();
    assert!(machine.is_in_reset(Device::SDMMC4));
    for register in [HOST_CONTROL, POWER_CONTROL] {
        machine.set(SDMMC4, register, 0);
    }
    machine.set(SDMMC4, HOST_CONTROL2, 0);
    machine.set(SDMMC4, VENDOR_CLOCK_CNTRL, 0);

    controller.awaken().unwrap();
    assert!(!machine.is_in_reset(Device::SDMMC4));
    assert_eq!(machine.get(APB_MISC, *park), !park_mask);
    assert_eq!(controller.bus_power(), BusPower::V1_8);
    assert_eq!(controller.bus_width(), BusWidth::Bits8);
    assert_eq!(controller.speed_mode(), SpeedMode::MmcHs200);
    assert_eq!(machine.get(SDMMC4, HOST_CONTROL2), 0x300B);
    assert_eq!(machine.get(SDMMC4, VENDOR_CLOCK_CNTRL), 0x0822_0000);
    assert!(controller.is_power_saving());
    assert!(controller.is_device_clock_enabled());
}

#[test]
fn commands() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = start_emmc(&machine);
    for (register, value) in [
        (RESPONSE0, 0x0302_0100),
        (RESPONSE1, 0x0706_0504),
        (RESPONSE2, 0x0B0A_0908),
        (RESPONSE3, 0x000E_0D0C),
    ] {
        machine.set(SDMMC4, register, value);
    }

    for (command, bits, response) in [
        (Command::new(0, 0, ResponseType::R0), 0x0000, [0; 4]),
        (
            Command::new(13, 0x2_0000, ResponseType::R1),
            0x0D1A,
            [0x0302_0100, 0, 0, 0],
        ),
        (
            Command::with_busy(6, 0x03B7_0200),
            0x061B,
            [0x0302_0100, 0, 0, 0],
        ),
        (
            Command::new(2, 0, ResponseType::R2),
            0x0209,
            [0x0302_0100, 0x0706_0504, 0x0B0A_0908, 0x000E_0D0C],
        ),
        (
            Command::new(1, 0x4000_0080, ResponseType::R3),
            0x0102,
            [0x0302_0100, 0, 0, 0],
        ),
        (
            Command::new(3, 0, ResponseType::R6),
            0x031A,
            [0x0302_0100, 0, 0, 0],
        ),
        (
            Command::new(8, 0x1AA, ResponseType::R7),
            0x081A,
            [0x0302_0100, 0, 0, 0],
        ),
    ] {
        let completion = controller.issue_command(&command, None).unwrap();
        assert_eq!(completion.response.0, response);
        assert_eq!(completion.block_count, 0);
        assert_eq!(machine.get(SDMMC4, COMMAND), bits);
        assert_eq!(machine.get(SDMMC4, ARGUMENT), command.argument);
    }

    assert_eq!(
        controller.issue_stop_transmission_command(),
        Ok(0x0302_0100)
    );
    assert_eq!(machine.get(SDMMC4, COMMAND), 0x0C1B);

    // Polling needs the status but not the interrupt.
    assert!(machine.written(NORMAL_INT_ENABLE).contains(&0x000B));
    assert!(machine.written(ERROR_INT_ENABLE).contains(&0x017F));
    assert_eq!(machine.get(SDMMC4, NORMAL_INT_ENABLE), 0);
    assert_eq!(machine.get(SDMMC4, ERROR_INT_ENABLE), 0);
    assert!(machine.written(NORMAL_SIGNAL_ENABLE).is_empty());
}

#[test]
fn transfers() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = start_emmc(&machine);
    machine.set(SDMMC4, RESPONSE3, 0x900);
    let mut buffer = Aligned([0; 1024]);
    let address = buffer.0.as_ptr().addr() as u64;

    let read = Command::new(index::READ_MULTIPLE_BLOCK, 7, ResponseType::R1);
    let transfer = Transfer::blocks(Buffer::FromDevice(&mut buffer.0), 512);
    let completion = controller.issue_command(&read, Some(transfer)).unwrap();
    assert_eq!(completion.block_count, 2);
    assert_eq!(completion.stop_response, 0x900);
    assert_eq!(machine.get(SDMMC4, ADMA_ADDRESS), address as u32);
    assert_eq!(
        machine.get(SDMMC4, UPPER_ADMA_ADDRESS),
        (address >> 32) as u32
    );
    assert_eq!(machine.get(SDMMC4, BLOCK_SIZE), 0x7200);
    assert_eq!(machine.get(SDMMC4, BLOCK_COUNT), 2);
    assert_eq!(machine.get(SDMMC4, TRANSFER_MODE), 0x37);
    assert_eq!(machine.get(SDMMC4, COMMAND), 0x123A);
    assert_eq!(
        machine.cache_calls.take(),
        [("flush", 1024), ("invalidate", 1024)]
    );

    let write = Command::new(index::WRITE_MULTIPLE_BLOCK, 7, ResponseType::R1);
    let transfer = Transfer::blocks(Buffer::ToDevice(&buffer.0), 512);
    controller.issue_command(&write, Some(transfer)).unwrap();
    assert_eq!(machine.get(SDMMC4, TRANSFER_MODE), 0x27);
    assert_eq!(machine.cache_calls.take(), [("flush", 1024)]);

    let read = Command::new(index::SEND_EXT_CSD, 0, ResponseType::R1);
    let transfer = Transfer::single(Buffer::FromDevice(&mut buffer.0[..512]));
    controller.issue_command(&read, Some(transfer)).unwrap();
    assert_eq!(machine.get(SDMMC4, TRANSFER_MODE), 0x11);
    assert_eq!(machine.get(SDMMC4, BLOCK_COUNT), 1);
}

#[test]
fn transfers_have_a_maximum_size() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = start_emmc(&machine);
    assert_eq!(controller.max_transfer_blocks(), 0xFFFF);
    let buffer = vec![Aligned([0; 64]); 0x2000];
    let buffer = buffer.iter().flat_map(|part| part.0).collect::<Vec<_>>();
    let offset = buffer.as_ptr().align_offset(8);
    let transfer = Transfer::blocks(Buffer::ToDevice(&buffer[offset..][..0x7FF80]), 1);
    let completion = controller.issue_command(&STATUS, Some(transfer)).unwrap();
    assert_eq!(completion.block_count, 0xFFFF);
    assert_eq!(machine.get(SDMMC4, BLOCK_COUNT), 0xFFFF);
    assert_eq!(machine.cache_calls.take(), [("flush", 0xFFFF)]);
}

#[test]
fn dma_continues_at_boundaries() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = start_emmc(&machine);
    let buffer = vec![0; 0x10_0000 + 8];
    let buffer = &buffer[buffer.as_ptr().align_offset(8)..][..0x10_0000];
    let address = buffer.as_ptr().addr() as u64;
    machine.statuses.borrow_mut().extend([
        // The first address is written before the command.
        COMMAND_COMPLETE | DMA_INTERRUPT,
        DMA_INTERRUPT,
    ]);

    let transfer = Transfer::blocks(Buffer::ToDevice(buffer), 512);
    controller.issue_command(&STATUS, Some(transfer)).unwrap();
    let next = (address & !0x7_FFFF) + 0x8_0000;
    let low = [address, next, next + 0x8_0000].map(|address| address as u32);
    assert_eq!(machine.written(ADMA_ADDRESS), low);
}

fn issue_transfer(controller: &mut Controller<&Machine>) -> Result<Completion> {
    let mut buffer = Aligned([0; 4096]);
    let transfer = Transfer::blocks(Buffer::FromDevice(&mut buffer.0), 512);
    controller.issue_command(&STATUS, Some(transfer))
}

#[test]
fn slow_transfers() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = start_emmc(&machine);

    // The transfer takes longer than one check of its progress.
    machine.statuses.borrow_mut().push_back(COMMAND_COMPLETE);
    machine.set_later(1_000_000, BLOCK_COUNT, 5);
    machine.set_later(2_500_000, BLOCK_COUNT, 3);
    machine.set_later(4_000_000, NORMAL_INT_STATUS, TRANSFER_COMPLETE.into());
    assert_eq!(issue_transfer(&mut controller).unwrap().block_count, 8);

    machine.writes.take();
    machine.statuses.borrow_mut().push_back(COMMAND_COMPLETE);
    machine.set_later(1_000_000, BLOCK_COUNT, 5);
    assert_eq!(
        issue_transfer(&mut controller),
        Err(sdmmc::TRANSFER_COMPLETE_SOFTWARE_TIMEOUT)
    );
    assert_eq!(machine.written(SOFTWARE_RESET), [6]);

    controller.set_check_transfer_interval(5000);
    machine.statuses.borrow_mut().push_back(COMMAND_COMPLETE);
    machine.set_later(4_000_000, NORMAL_INT_STATUS, TRANSFER_COMPLETE.into());
    issue_transfer(&mut controller).unwrap();
    controller.reset_check_transfer_interval();
    machine.statuses.borrow_mut().push_back(COMMAND_COMPLETE);
    machine.set_later(4_000_000, NORMAL_INT_STATUS, TRANSFER_COMPLETE.into());
    assert_eq!(
        issue_transfer(&mut controller),
        Err(sdmmc::TRANSFER_COMPLETE_SOFTWARE_TIMEOUT)
    );
}

#[test]
fn error_interrupts() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = start_emmc(&machine);
    for (error, auto_command_error, expected) in [
        (1 << 0, 0, sdmmc::RESPONSE_TIMEOUT_ERROR),
        (1 << 1, 0, sdmmc::RESPONSE_CRC_ERROR),
        (1 << 2, 0, sdmmc::RESPONSE_END_BIT_ERROR),
        (1 << 3, 0, sdmmc::RESPONSE_INDEX_ERROR),
        (1 << 4, 0, sdmmc::DATA_TIMEOUT_ERROR),
        (1 << 5, 0, sdmmc::DATA_CRC_ERROR),
        (1 << 6, 0, sdmmc::DATA_END_BIT_ERROR),
        (0xFF, 0, sdmmc::RESPONSE_INDEX_ERROR),
        (1 << 9, 0, sdmmc::SD_HOST_STANDARD_UNKNOWN_ERROR),
        (1 << 8, 1 << 1, sdmmc::AUTO_COMMAND_RESPONSE_TIMEOUT_ERROR),
        (1 << 8, 1 << 2, sdmmc::AUTO_COMMAND_RESPONSE_CRC_ERROR),
        (1 << 8, 1 << 3, sdmmc::AUTO_COMMAND_RESPONSE_END_BIT_ERROR),
        (1 << 8, 1 << 4, sdmmc::AUTO_COMMAND_RESPONSE_INDEX_ERROR),
        (1 << 8, 0, sdmmc::SD_HOST_STANDARD_UNKNOWN_AUTO_CMD_ERROR),
    ] {
        machine.writes.take();
        machine.set(SDMMC4, ERROR_INT_STATUS, error);
        machine.set(SDMMC4, ACMD12_ERR, auto_command_error);
        machine.statuses.borrow_mut().push_back(ERROR_INTERRUPT);
        assert_eq!(issue_transfer(&mut controller), Err::<_, Error>(expected));
        assert_eq!(machine.get(SDMMC4, ERROR_INT_STATUS), 0);
        assert_eq!(machine.written(SOFTWARE_RESET), [6]);
        assert_eq!(machine.get(SDMMC4, NORMAL_INT_ENABLE), 0);
        machine.set(SDMMC4, NORMAL_INT_STATUS, 0);
    }
}

#[test]
fn command_timeouts() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = start_emmc(&machine);
    let busy = Command::with_busy(index::SWITCH, 0);
    // The result stays the same if the lines cannot be reset.
    for is_reset_stuck in [false, true] {
        machine.is_reset_stuck.set(is_reset_stuck);
        for (command, state, status, expected) in [
            (
                STATUS,
                0x1,
                None,
                sdmmc::COMMAND_INHIBIT_CMD_SOFTWARE_TIMEOUT,
            ),
            (busy, 0x2, None, sdmmc::COMMAND_INHIBIT_DAT_SOFTWARE_TIMEOUT),
            (busy, 0, None, sdmmc::BUSY_SOFTWARE_TIMEOUT),
            (STATUS, 0, Some(0), sdmmc::COMMAND_COMPLETE_SOFTWARE_TIMEOUT),
        ] {
            machine.set(SDMMC4, PRESENT_STATE, state);
            machine.statuses.borrow_mut().extend(status);
            assert_eq!(controller.issue_command(&command, None), Err(expected));
        }
    }
    // Only commands that use the data lines wait for them.
    machine.set(SDMMC4, PRESENT_STATE, 0x2);
    controller.issue_command(&STATUS, None).unwrap();
}

#[test]
fn power_saving_stops_the_clock() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = start_emmc(&machine);
    controller.set_power_saving(true);
    assert_eq!(machine.get(SDMMC4, CLOCK_CONTROL) & 4, 0);
    machine.writes.take();
    controller.issue_command(&STATUS, None).unwrap();
    let is_running = machine.written(CLOCK_CONTROL).into_iter();
    let is_running = is_running.map(|value| value & 4 != 0).collect::<Vec<_>>();
    assert_eq!(is_running, [true, false]);
    controller.set_power_saving(false);
    assert_eq!(machine.get(SDMMC4, CLOCK_CONTROL) & 4, 4);
}

#[test]
#[should_panic]
fn commands_need_the_device_clock() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = start_emmc(&machine);
    controller.disable_device_clock();
    let _ = controller.issue_command(&STATUS, None);
}

#[test]
fn tuning() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = start_emmc(&machine);
    controller.set_speed_mode(SpeedMode::MmcHs200).unwrap();

    machine.tuning_commands.set(20);
    controller.tune(SpeedMode::MmcHs200, 21).unwrap();
    assert_eq!(machine.written(COMMAND), [0x153A; 20]);
    assert_eq!(machine.get(SDMMC4, BLOCK_SIZE), 128);
    assert_eq!(machine.get(SDMMC4, BLOCK_COUNT), 1);
    assert_eq!(machine.get(SDMMC4, TRANSFER_MODE), 0x10);
    // 128 tries, a step of one, and the hardware updates the tap.
    assert_eq!(
        machine.get(SDMMC4, VENDOR_TUNING_CNTRL0),
        1 << 17 | 2 << 13 | 1 << 6
    );
    assert_eq!(machine.get(SDMMC4, NORMAL_INT_ENABLE), 0);

    machine.writes.take();
    machine.set(SDMMC4, HOST_CONTROL2, 0x300B);
    machine.tuning_commands.set(1000);
    assert_eq!(
        controller.tune(SpeedMode::MmcHs200, 21),
        Err(sdmmc::TUNING_FAILED)
    );
    assert_eq!(machine.written(COMMAND).len(), 129);
}

#[test]
fn drive_strength() {
    for (soc, status, expected, strength) in [
        (Soc::Erista, 0x1F, sdmmc::SDMMC_COMP_SHORT_TO_GND, None),
        (Soc::Erista, 0, sdmmc::SDMMC_COMP_OPEN, None),
        (
            Soc::Erista,
            1 << 31,
            sdmmc::DRIVE_STRENGTH_CALIBRATION_SOFTWARE_TIMEOUT,
            Some(0x10),
        ),
        (
            Soc::Mariko,
            1 << 31,
            sdmmc::DRIVE_STRENGTH_CALIBRATION_SOFTWARE_TIMEOUT,
            Some(0xA),
        ),
    ] {
        let machine = Machine::new(soc, SDMMC4);
        machine.set(SDMMC4, AUTO_CAL_STATUS, status);
        let controller = start_emmc(&machine);
        assert_eq!(controller.internal_status(), Err(expected));

        let pads = machine.get(APB_MISC, apb_misc::GP_EMMC4_PAD_CFGPADCTRL);
        let down = apb_misc::GP_EMMC4_PAD_CFGPADCTRL_CFG2TMC_EMMC4_PAD_DRVDN_COMP;
        let up = apb_misc::GP_EMMC4_PAD_CFGPADCTRL_CFG2TMC_EMMC4_PAD_DRVUP_COMP;
        let expected = strength.unwrap_or(0);
        assert_eq!((down.get(pads), up.get(pads)), (expected, expected));
        let is_enabled = machine.get(SDMMC4, AUTO_CAL_CONFIG) & 1 << 29 != 0;
        assert_eq!(is_enabled, strength.is_none());
    }
}

#[test]
fn internal_clock_timeout() {
    struct Broken<'a>(&'a Machine);
    impl Timer for Broken<'_> {
        fn now_us(&self) -> u32 {
            self.0.now_us()
        }
        fn wait_us(&self, us: u32) {
            self.0.wait_us(us);
        }
    }
    impl DataCache for Broken<'_> {
        fn store(&self, _: &[u8]) {}
        fn flush(&self, _: &[u8]) {}
        fn invalidate(&self, _: &mut [u8]) {}
    }
    /// The internal clock never gets stable.
    struct BrokenAccess<'a>(Access<'a>);
    impl<B: Block> Registers<B> for BrokenAccess<'_> {
        fn read<T: RegisterValue>(&self, register: Register<B, T>) -> T {
            let value: T = self.0.read(register);
            if self.0.base == SDMMC4 && register.offset() == CLOCK_CONTROL.offset() {
                return value & !T::from_u32(2);
            }
            value
        }
        fn write<T: RegisterValue>(&self, register: Register<B, T>, value: T) {
            self.0.write(register, value);
        }
    }
    impl<'a> Environment for Broken<'a> {
        type Registers<B: Block> = BrokenAccess<'a>;
        fn registers<B: Block>(&self, location: Location<B>) -> BrokenAccess<'a> {
            BrokenAccess(self.0.registers(location))
        }
        fn soc(&self) -> Soc {
            Soc::Erista
        }
    }

    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = Controller::new(Instance::Sdmmc4, Broken(&machine));
    controller.initialize();
    assert_eq!(
        controller.startup(
            BusPower::V1_8,
            BusWidth::Bits1,
            SpeedMode::MmcIdentification,
            false
        ),
        Err(sdmmc::INTERNAL_CLOCK_STABLE_SOFTWARE_TIMEOUT)
    );
}

const POWER_PIN: u64 = GPIO + 0x120;
const BUS_PINS: u64 = GPIO + 0x320;

#[test]
fn sd_card_power() {
    let machine = Machine::new(Soc::Erista, SDMMC1);
    let schmitt = |machine: &Machine| {
        let clock = machine.get(APB_MISC, pinmux::AUX_SDMMC1_CLK);
        pinmux::AUX_E_SCHMT.get(clock) == Switch::Enable
    };
    let is_high_voltage = |machine: &Machine| {
        pmc::PWR_DET_VAL_SDMMC1.get(machine.get(PMC, pmc::PWR_DET_VAL)) == Switch::Enable
    };

    let mut controller = start_sd_card(&machine);
    // The pin is an output that starts low.
    assert_eq!(machine.written_to(POWER_PIN + 0x80), [0x1000, 0x1010]);
    assert_eq!(machine.load(POWER_PIN - 0x20, 4), 0x10);
    assert_eq!(machine.load(POWER_PIN - 0x10, 4), 0x10);
    assert_eq!(machine.regulator.get(), 0xF2);
    assert_eq!(machine.get(I2C5, i2c::CLK_DIVISOR_REGISTER), 5 << 16 | 1);
    assert!(is_high_voltage(&machine));
    assert!(!schmitt(&machine));
    assert_eq!(controller.bus_power(), BusPower::V3_3);
    assert_eq!(controller.device_clock_khz(), 387);
    assert_eq!(machine.get(SDMMC1, AUTO_CAL_CONFIG), 0xA000_7D00);
    assert!(!controller.supports_bus_width(BusWidth::Bits8));

    // The card pulls the lines up again when it has the new voltage.
    machine.set(SDMMC1, PRESENT_STATE, 0);
    machine.events.borrow_mut().push((
        machine.time.get().wrapping_add(3000),
        SDMMC1 + PRESENT_STATE.offset() as u64 + 2,
        0xF0,
    ));
    controller.switch_to_sdr12().unwrap();
    assert_eq!(machine.regulator.get(), 0xD4);
    assert!(!is_high_voltage(&machine));
    assert!(schmitt(&machine));
    assert_eq!(controller.bus_power(), BusPower::V1_8);
    assert_eq!(controller.speed_mode(), SpeedMode::SdCardSdr12);
    assert_eq!(controller.device_clock_khz(), 24_728);
    assert_eq!(machine.get(SDMMC1, AUTO_CAL_CONFIG), 0xA000_7B7B);

    machine.writes.take();
    controller.shutdown();
    assert_eq!(machine.regulator.get(), 0x14);
    assert_eq!(machine.load(POWER_PIN, 4), 0);
    // The bus is high until the card is off.
    assert_eq!(machine.written_to(BUS_PINS + 0x80), [0x3F3F, 0x3F00]);
    assert_eq!(machine.load(BUS_PINS - 0x20, 4), 0);
    assert_eq!(
        pmc::NO_IOPOWER_SDMMC1.get(machine.get(PMC, pmc::NO_IOPOWER)),
        Switch::Enable
    );
    assert!(is_high_voltage(&machine));

    // A card that never got the lower voltage gets it before power off.
    let mut controller = start_sd_card(&machine);
    controller.shutdown();
    assert_eq!(machine.regulator.get(), 0x14);
}

#[test]
fn sd_card_refuses_the_lower_voltage() {
    let machine = Machine::new(Soc::Mariko, SDMMC1);
    let mut controller = start_sd_card(&machine);
    assert_eq!(
        controller.switch_to_sdr12(),
        Err(sdmmc::SD_CARD_NOT_READY_TO_VOLTAGE_SWITCH)
    );
    machine.set(SDMMC1, PRESENT_STATE, 0);
    assert_eq!(
        controller.switch_to_sdr12(),
        Err(sdmmc::SD_CARD_NOT_COMPLETE_VOLTAGE_SWITCH)
    );
}

#[test]
fn sd_card_calibrates_after_the_clock_stopped() {
    for (soc, count) in [(Soc::Erista, 1), (Soc::Mariko, 0)] {
        let machine = Machine::new(soc, SDMMC1);
        let mut controller = start_sd_card(&machine);
        controller.set_power_saving(true);
        machine.writes.take();
        controller.issue_command(&STATUS, None).unwrap();
        assert_eq!(machine.written(AUTO_CAL_CONFIG).len(), count);
    }
}

#[test]
fn interrupts_and_device_addresses() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = start_emmc(Process(&machine));
    let mut buffer = Aligned([0; 2048]);
    let address = buffer.0.as_ptr().addr();
    controller.register_device_virtual_address(address, 2048, 0x1_8000_0000);
    let issue = |controller: &mut Controller<Process<'_>>, buffer: &mut [u8]| {
        let transfer = Transfer::blocks(Buffer::FromDevice(buffer), 512);
        controller.issue_command(&STATUS, Some(transfer))
    };

    issue(&mut controller, &mut buffer.0[512..]).unwrap();
    assert_eq!(machine.get(SDMMC4, ADMA_ADDRESS), 0x8000_0200);
    assert_eq!(machine.get(SDMMC4, UPPER_ADMA_ADDRESS), 1);
    assert_eq!(machine.get(SDMMC4, NORMAL_SIGNAL_ENABLE), 0);
    assert_eq!(machine.get(SDMMC4, ERROR_SIGNAL_ENABLE), 0);

    // A boundary is not the end of the transfer.
    machine.writes.take();
    machine
        .statuses
        .borrow_mut()
        .extend([COMMAND_COMPLETE | DMA_INTERRUPT]);
    issue(&mut controller, &mut buffer.0).unwrap();
    assert_eq!(machine.written(ADMA_ADDRESS), [0x8000_0000, 0x8008_0000]);

    machine.wakeups.borrow_mut().push_back(Wakeup::Timeout);
    assert_eq!(
        issue(&mut controller, &mut buffer.0),
        Err(sdmmc::COMMAND_COMPLETE_SOFTWARE_TIMEOUT)
    );
    machine.set(SDMMC4, NORMAL_INT_STATUS, 0);
    machine
        .wakeups
        .borrow_mut()
        .extend([Wakeup::Interrupt, Wakeup::Timeout]);
    assert_eq!(
        issue(&mut controller, &mut buffer.0),
        Err(sdmmc::TRANSFER_COMPLETE_SOFTWARE_TIMEOUT)
    );
    machine.set(SDMMC4, NORMAL_INT_STATUS, 0);

    // The controller must not write to the buffer after a removal.
    machine.writes.take();
    machine
        .wakeups
        .borrow_mut()
        .extend([Wakeup::Interrupt, Wakeup::Removed]);
    assert_eq!(
        issue(&mut controller, &mut buffer.0),
        Err(sdmmc::DEVICE_REMOVED)
    );
    assert_eq!(machine.written(SOFTWARE_RESET), [6]);
    machine.set(SDMMC4, NORMAL_INT_STATUS, 0);

    machine.is_removed.set(true);
    assert!(controller.is_removed());
    assert_eq!(
        controller.issue_command(&STATUS, None),
        Err(sdmmc::DEVICE_REMOVED)
    );
    controller.clear_removed();
    controller.issue_command(&STATUS, None).unwrap();

    machine.tuning_commands.set(3);
    controller.set_speed_mode(SpeedMode::MmcHs200).unwrap();
    controller.tune(SpeedMode::MmcHs200, 21).unwrap();

    controller.unregister_device_virtual_address(address, 2048, 0x1_8000_0000);
}

#[test]
#[should_panic(expected = "the buffer is not registered")]
fn unknown_buffers() {
    let machine = Machine::new(Soc::Erista, SDMMC4);
    let mut controller = start_emmc(Process(&machine));
    let mut buffer = Aligned([0; 512]);
    let transfer = Transfer::single(Buffer::FromDevice(&mut buffer.0));
    let _ = controller.issue_command(&STATUS, Some(transfer));
}
