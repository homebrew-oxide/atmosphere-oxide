// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::RefCell;

use ams_dd::DataCache;
use ams_display::registers::dc::Dc;
use ams_display::registers::dsi::Dsi;
use ams_display::{Display, DisplayHardware, FrameBuffer, Stage};
use ams_exo_soc::fuse;
use ams_os::{expect_success, flush_data_cache, system_tick, thread, tick_to_time_span};
use ams_pwm::Channel;
use ams_pwm::device_code::LCD_BACKLIGHT;
use ams_reg::Registers;
use ams_smc::HardwareType;
use ams_tegra::apb_misc::ApbMisc;
use ams_tegra::clkrst::ClkRst;
use ams_tegra::gpio::Gpio;
use ams_tegra::mipi_cal::MipiCal;
use ams_tegra::pinmux::Pinmux;
use ams_tegra::pmc::Pmc;
use ams_util::{TimeSpan, Timer};

use crate::Board;
use crate::pictures::{self, Picture};
use crate::pmic::open_pmic;

/// The display of the console, which shows one picture at a time.
///
/// The display is only on while it shows something.
#[derive(Debug)]
pub struct Screen<'a, B: Board> {
    display: Display<Hardware<'a, B>>,
    mapping: Option<B::FrameBufferMapping>,
    brightness: u32,
}

impl<'a, B: Board> Screen<'a, B> {
    pub fn new(board: &'a B, frame_buffer: FrameBuffer) -> Self {
        let hardware = Hardware {
            board,
            backlight: RefCell::new(None),
        };
        let model = model(board.hardware_type());
        Self {
            display: Display::new(hardware, model, Stage::System, frame_buffer),
            mapping: None,
            brightness: 100,
        }
    }

    /// Changes the brightness of the next picture, in percent.
    #[doc(alias = "SetDisplayBrightness")]
    pub fn set_brightness(&mut self, percent: u32) {
        self.brightness = percent;
    }

    pub const fn is_on(&self) -> bool {
        self.display.is_initialized()
    }

    fn turn_on(&mut self) {
        self.display.frame_buffer_mut().clear();
        self.mapping = Some(self.display.hardware().board.map_frame_buffer());
        self.display.initialize();
    }

    fn show(&self) {
        self.display.flush();
        self.display.show(self.brightness);
    }

    /// Turns the display off again.
    #[doc(alias = "FinalizeDisplay")]
    #[doc(alias = "EndShowChargingIcon")]
    pub fn turn_off(&mut self) {
        let board = self.display.hardware().board;
        self.display.shut_down(|| board.frame_count());
        self.mapping = None;
    }

    fn show_for(&mut self, picture: &Picture, time: TimeSpan) {
        self.turn_on();
        picture.draw(self.display.frame_buffer_mut());
        self.show();
        thread::sleep(time);
        self.turn_off();
    }

    /// Shows the splash screen for two seconds.
    #[doc(alias = "ShowSplashScreen")]
    pub fn show_splash(&mut self) {
        self.show_for(&pictures::SPLASH, TimeSpan::from_secs(2));
    }

    /// Shows for five seconds that the battery is empty.
    #[doc(alias = "ShowLowBatteryIcon")]
    pub fn show_low_battery(&mut self) {
        self.show_for(&pictures::LOW_BATTERY, TimeSpan::from_secs(5));
    }

    /// Shows how full the battery is until [`Self::turn_off`]. Up to 15 percent, it is red.
    #[doc(alias = "StartShowChargingIcon")]
    pub fn show_charging(&mut self, percentage: i32) {
        self.turn_on();
        pictures::draw_charging(percentage, self.display.frame_buffer_mut());
        self.show();
    }
}

const fn model(hardware_type: HardwareType) -> fuse::HardwareType {
    match hardware_type {
        HardwareType::ICOSA => fuse::HardwareType::Icosa,
        HardwareType::COPPER => fuse::HardwareType::Copper,
        HardwareType::HOAG => fuse::HardwareType::Hoag,
        HardwareType::IOWA => fuse::HardwareType::Iowa,
        HardwareType::CALCIO => fuse::HardwareType::Calcio,
        HardwareType::AULA => fuse::HardwareType::Aula,
        _ => fuse::HardwareType::Undefined,
    }
}

struct Hardware<'a, B: Board> {
    board: &'a B,
    /// Only open while the display is on.
    backlight: RefCell<Option<B::Channel<'a>>>,
}

impl<B: Board> core::fmt::Debug for Hardware<'_, B> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Hardware").finish_non_exhaustive()
    }
}

impl<B: Board> Timer for Hardware<'_, B> {
    fn now_us(&self) -> u32 {
        tick_to_time_span(system_tick()).as_micros() as u32
    }

    fn wait_us(&self, us: u32) {
        thread::sleep(TimeSpan::from_micros(us.into()));
    }
}

impl<B: Board> DataCache for Hardware<'_, B> {
    fn store(&self, buffer: &[u8]) {
        flush_data_cache(buffer);
    }

    fn flush(&self, buffer: &[u8]) {
        flush_data_cache(buffer);
    }

    fn invalidate(&self, buffer: &mut [u8]) {
        flush_data_cache(buffer);
    }
}

impl<B: Board> DisplayHardware for Hardware<'_, B> {
    fn clk_rst(&self) -> &impl Registers<ClkRst> {
        self.board.clk_rst()
    }

    fn pmc(&self) -> &impl Registers<Pmc> {
        self.board.pmc()
    }

    fn apb_misc(&self) -> &impl Registers<ApbMisc> {
        self.board.apb_misc()
    }

    fn pinmux(&self) -> &impl Registers<Pinmux> {
        self.board.pinmux()
    }

    fn gpio(&self) -> &impl Registers<Gpio> {
        self.board.gpio()
    }

    fn mipi_cal(&self) -> &impl Registers<MipiCal> {
        self.board.mipi_cal()
    }

    fn dc(&self) -> &impl Registers<Dc> {
        self.board.dc()
    }

    fn dsi(&self) -> &impl Registers<Dsi> {
        self.board.dsi()
    }

    fn write_pmic(&self, register: u8, value: u8) {
        self.write_pmic_registers(&[(register, value)]);
    }

    fn write_pmic_registers(&self, writes: &[(u8, u8)]) {
        let pmic = open_pmic(self.board);
        for (register, value) in writes {
            // The display just stays dark then.
            let _ = pmic.write(*register, *value);
        }
    }

    fn prepare_backlight(&self) {
        const PERIOD: TimeSpan = TimeSpan::from_nanos(33_898);

        let channel = expect_success(self.board.open_channel(LCD_BACKLIGHT));
        // The controller has this period.
        let _ = channel.set_period(PERIOD);
        self.backlight.replace(Some(channel));
    }

    /// Closes the channel when it turns the backlight off.
    fn set_backlight(&self, brightness: u32) {
        let mut backlight = self.backlight.borrow_mut();
        let Some(channel) = backlight.as_ref() else {
            return;
        };
        if brightness == 0 {
            let _ = channel.set_enabled(false);
            *backlight = None;
        } else {
            let _ = channel.set_scale(brightness.into());
            let _ = channel.set_enabled(true);
        }
    }
}
