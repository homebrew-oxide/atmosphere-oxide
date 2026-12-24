// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console that records what the program does with its chips and its display.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::rc::Rc;

use ams_boot::{Board, prepare_console};
use ams_dd::DeviceCode;
use ams_display::registers::dc::Dc;
use ams_display::registers::dsi::{self, Dsi};
use ams_display::{FrameBuffer, PIXEL_COUNT};
use ams_exo_mock::{Block, Bus};
use ams_fs::{MemoryStorage, Storage};
use ams_gpio::{Direction, Pad, Value};
use ams_i2c::device_code::{BQ24193, MAX17050, MAX77620_PMIC, MAX77620_RTC};
use ams_i2c::{Device, TransactionOption};
use ams_pwm::Channel;
use ams_reg::{Register, Registers};
use ams_results::{Result, fs, i2c, pwm};
use ams_smc::HardwareType;
use ams_spl::BootReasonValue;
use ams_svc_user::simulation;
use ams_tegra::apb_misc::ApbMisc;
use ams_tegra::clkrst::ClkRst;
use ams_tegra::gpio::Gpio;
use ams_tegra::mipi_cal::MipiCal;
use ams_tegra::pinmux::Pinmux;
use ams_tegra::pmc::Pmc;
use ams_util::TimeSpan;
use ams_wec::WakeController;

pub const PLLU_BASE: Register<ClkRst> = Register::new(0x0C0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A picture appears with this brightness in percent.
    Show(i32),
    /// The display is off again.
    Hide,
    /// What the other programs learn about the start.
    Reason(BootReasonValue),
    RepairImages,
    End(End),
}

/// How the program ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The rest of the system can start.
    Done,
    ShutDown,
    Restart,
    RestartWithPayload,
}

type Behavior = Box<dyn Fn(TimeSpan) -> u16>;

/// A chip with 256 registers of one or two bytes.
#[derive(Default)]
pub struct Chip {
    registers: RefCell<BTreeMap<u8, u16>>,
    behaviors: RefCell<BTreeMap<u8, Behavior>>,
    writes: RefCell<Vec<(u8, u16)>>,
    pub is_broken: Cell<bool>,
}

impl Chip {
    pub fn preset(&self, address: u8, value: u16) {
        self.registers.borrow_mut().insert(address, value);
    }

    /// Lets the value of a register depend on the time since the start.
    pub fn on_read(&self, address: u8, value: impl Fn(TimeSpan) -> u16 + 'static) {
        self.behaviors.borrow_mut().insert(address, Box::new(value));
    }

    pub fn get(&self, address: u8) -> u16 {
        if let Some(behavior) = self.behaviors.borrow().get(&address) {
            return behavior(simulation::now());
        }
        self.registers
            .borrow()
            .get(&address)
            .copied()
            .unwrap_or_default()
    }

    pub fn take_writes(&self) -> Vec<(u8, u16)> {
        self.writes.take()
    }
}

struct Session<'a> {
    console: &'a Console,
    chip: &'a Chip,
}

impl Device for Session<'_> {
    fn send(&self, data: &[u8], _option: TransactionOption) -> Result {
        if self.chip.is_broken.get() {
            return Err(i2c::NO_ACK);
        }
        let (address, value) = match *data {
            [address, value] => (address, u16::from(value)),
            [address, low, high] => (address, u16::from_le_bytes([low, high])),
            _ => unreachable!(),
        };
        self.chip.preset(address, value);
        self.chip.writes.borrow_mut().push((address, value));
        if std::ptr::eq(self.chip, &self.console.pmic) && address == 0x41 && value & 0x80 != 0 {
            resume_unwind(Box::new(match self.chip.get(0x42) & 0x80 {
                0 => End::ShutDown,
                _ => End::Restart,
            }));
        }
        Ok(())
    }

    fn receive(&self, _buffer: &mut [u8], _option: TransactionOption) -> Result {
        unreachable!()
    }

    fn execute_command_list(&self, buffer: &mut [u8], commands: &[u8]) -> Result {
        if self.chip.is_broken.get() {
            return Err(i2c::NO_ACK);
        }
        // Sending one byte is the first command: what to do, how many bytes, the address.
        let value = self.chip.get(commands[2]);
        buffer.copy_from_slice(&value.to_le_bytes()[..buffer.len()]);
        Ok(())
    }

    fn set_retry_policy(&self, _max_retry_count: i32, _retry_interval_us: i32) {
        unreachable!()
    }
}

struct ChargePin;

impl Pad for ChargePin {
    fn direction(&self) -> Result<Direction> {
        unreachable!()
    }

    fn set_direction(&self, _direction: Direction) -> Result {
        Ok(())
    }

    fn value(&self) -> Result<Value> {
        Ok(Value::Low)
    }

    fn set_value(&self, _value: Value) -> Result {
        Ok(())
    }
}

pub struct Backlight<'a> {
    console: &'a Console,
    brightness: Cell<i32>,
}

impl Channel for Backlight<'_> {
    fn period(&self) -> Result<TimeSpan> {
        unreachable!()
    }

    fn set_period(&self, _period: TimeSpan) -> Result {
        Err(pwm::INVALID_ARGUMENT)
    }

    fn duty(&self) -> Result<i32> {
        unreachable!()
    }

    fn set_duty(&self, _duty: i32) -> Result {
        unreachable!()
    }

    fn is_enabled(&self) -> Result<bool> {
        unreachable!()
    }

    fn set_enabled(&self, is_enabled: bool) -> Result {
        if is_enabled {
            log(&self.console.events, Event::Show(self.brightness.get()));
        }
        Ok(())
    }

    fn scale(&self) -> Result<f64> {
        unreachable!()
    }

    fn set_scale(&self, percent: f64) -> Result {
        self.brightness.set(percent as i32);
        Ok(())
    }
}

type Events = Rc<RefCell<Vec<(i64, Event)>>>;

fn log(events: &Events, event: Event) {
    let time = simulation::now().as_millis();
    events.borrow_mut().push((time, event));
}

pub struct Mapping(Events);

impl Drop for Mapping {
    fn drop(&mut self) {
        log(&self.0, Event::Hide);
    }
}

pub struct Console {
    pub hardware_type: HardwareType,
    pub charger: Chip,
    pub gauge: Chip,
    pub pmic: Chip,
    pub rtc: Chip,
    pub is_recovery_boot: Cell<bool>,
    pub needs_repair: Cell<bool>,
    pub calibration: RefCell<Option<Vec<u8>>>,
    pub clk_rst: Block<ClkRst>,
    pub pmc: Block<Pmc>,
    apb_misc: Block<ApbMisc>,
    pub pinmux: Block<Pinmux>,
    gpio: Block<Gpio>,
    mipi_cal: Block<MipiCal>,
    dc: Block<Dc>,
    dsi: Block<Dsi>,
    wake_controller: WakeController<Block<Pmc>>,
    frames: Cell<u32>,
    events: Events,
}

impl Console {
    /// Creates a console with a half full battery and without a charger, which somebody turns on
    /// with the power button.
    pub fn new(hardware_type: HardwareType) -> Self {
        const UTMIP_PLL_CFG0: Register<ClkRst> = Register::new(0x480);

        let bus = Bus::new();
        let console = Self {
            hardware_type,
            charger: Chip::default(),
            gauge: Chip::default(),
            pmic: Chip::default(),
            rtc: Chip::default(),
            is_recovery_boot: Cell::new(false),
            needs_repair: Cell::new(false),
            calibration: RefCell::new(None),
            clk_rst: bus.block("clk_rst"),
            pmc: bus.block("pmc"),
            apb_misc: bus.block("apb_misc"),
            pinmux: bus.block("pinmux"),
            gpio: bus.block("gpio"),
            mipi_cal: bus.block("mipi_cal"),
            dc: bus.block("dc"),
            dsi: bus.block("dsi"),
            wake_controller: WakeController::new(bus.block("wake")),
            frames: Cell::new(0),
            events: Rc::default(),
        };
        console.clk_rst.preset(PLLU_BASE, 0x0001_1902);
        console.clk_rst.preset(UTMIP_PLL_CFG0, 0x0019_0100);
        console.dsi.on_write(dsi::TRIGGER, |_| 0);
        console.dsi.on_write(dsi::HOST_CONTROL, |value| value & !8);
        console.pmic.on_read(0x0B, |time| match time.as_millis() {
            0..1000 => 0x08,
            _ => 0,
        });
        console.charger.preset(0x00, 0x02);
        console.set_charge(|_| 50);
        console.gauge.preset(0x08, 25 << 8);
        console.set_voltage(3500);
        console
    }

    /// Sets the charge of the battery in percent.
    pub fn set_charge(&self, percent: impl Fn(TimeSpan) -> u16 + 'static) {
        self.gauge.on_read(0x06, move |time| percent(time) << 8);
    }

    /// Sets the average voltage of the battery in millivolts.
    pub fn set_voltage(&self, millivolts: u32) {
        self.gauge.preset(0x19, (millivolts * 64 / 5) as u16);
    }

    pub fn connect_charger(&self) {
        self.pmic.preset(0x15, 0x02);
    }

    /// Runs the program. Returns what happened at which time in milliseconds.
    pub fn start(&self) -> Vec<(i64, Event)> {
        let pixels = Box::leak(vec![0; PIXEL_COUNT].into_boxed_slice());
        // SAFETY: There is no display controller that reads the pixels.
        let frame_buffer = unsafe { FrameBuffer::new(pixels.try_into().unwrap(), 0xC000_0000) };
        let run = || prepare_console(self, frame_buffer);
        let end = match catch_unwind(AssertUnwindSafe(run)) {
            Ok(()) => End::Done,
            Err(payload) => *payload
                .downcast()
                .unwrap_or_else(|panic| resume_unwind(panic)),
        };
        log(&self.events, Event::End(end));
        self.events.take()
    }
}

impl Board for Console {
    type Channel<'a> = Backlight<'a>;
    type FrameBufferMapping = Mapping;

    fn clk_rst(&self) -> &impl Registers<ClkRst> {
        &self.clk_rst
    }

    fn pmc(&self) -> &impl Registers<Pmc> {
        &self.pmc
    }

    fn apb_misc(&self) -> &impl Registers<ApbMisc> {
        &self.apb_misc
    }

    fn pinmux(&self) -> &impl Registers<Pinmux> {
        &self.pinmux
    }

    fn gpio(&self) -> &impl Registers<Gpio> {
        &self.gpio
    }

    fn mipi_cal(&self) -> &impl Registers<MipiCal> {
        &self.mipi_cal
    }

    fn dc(&self) -> &impl Registers<Dc> {
        &self.dc
    }

    fn dsi(&self) -> &impl Registers<Dsi> {
        &self.dsi
    }

    fn wake_controller(&self) -> &WakeController<impl Registers<Pmc>> {
        &self.wake_controller
    }

    fn frame_count(&self) -> u32 {
        self.frames.replace(self.frames.get() + 1)
    }

    fn open_device(&self, code: DeviceCode) -> Result<impl Device> {
        let chip = match code {
            BQ24193 => &self.charger,
            MAX17050 => &self.gauge,
            MAX77620_PMIC => &self.pmic,
            MAX77620_RTC => &self.rtc,
            _ => unreachable!(),
        };
        Ok(Session {
            console: self,
            chip,
        })
    }

    fn open_pad(&self, _code: DeviceCode) -> Result<impl Pad> {
        Ok(ChargePin)
    }

    fn open_channel(&self, _code: DeviceCode) -> Result<Backlight<'_>> {
        Ok(Backlight {
            console: self,
            brightness: Cell::new(0),
        })
    }

    fn map_frame_buffer(&self) -> Mapping {
        Mapping(self.events.clone())
    }

    fn hardware_type(&self) -> HardwareType {
        self.hardware_type
    }

    fn open_calibration(&self) -> Result<impl Storage> {
        let content = self.calibration.borrow().clone();
        content.map(MemoryStorage::new).ok_or(fs::TARGET_NOT_FOUND)
    }

    fn is_recovery_boot(&self) -> bool {
        self.is_recovery_boot.get()
    }

    fn log_port(&self) -> u8 {
        0
    }

    fn set_boot_reason(&self, value: BootReasonValue) -> Result {
        log(&self.events, Event::Reason(value));
        Ok(())
    }

    fn repair_boot_images(&self) -> bool {
        log(&self.events, Event::RepairImages);
        self.needs_repair.get()
    }

    fn reboot_to_payload(&self) -> ! {
        resume_unwind(Box::new(End::RestartWithPayload))
    }
}
