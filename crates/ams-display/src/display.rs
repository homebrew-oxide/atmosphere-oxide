// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_exo_soc::fuse::{HardwareType, SocType};
use ams_exo_soc::gpio::Port;
use ams_reg::{Block, Registers};
use ams_tegra::Switch;
use ams_tegra::apb_misc;
use ams_tegra::clkrst::{self, ClkSourceDsiaLpClkSrc, ClkSourceUartFstMipiCalClkSrc, Device};
use ams_tegra::mipi_cal::{MIPI_BIAS_PAD_CFG0, MIPI_BIAS_PAD_CFG2};
use ams_tegra::pinmux::{
    AUX_LCD_BL_EN, AUX_LCD_BL_PWM, AUX_LCD_BL_PWM_PM, AUX_LCD_RST, AUX_NFC_EN, AUX_NFC_INT,
    AUX_PUPD, AUX_TRISTATE, AuxLcdBlPwmPm, AuxPupd,
};
use ams_tegra::pmc::{IO_DPD_REQ, IO_DPD_REQ_CODE, IO_DPD2_REQ, IO_DPD2_REQ_CODE, IoDpdCode};

use crate::registers::{dc, dsi};
use crate::tables::{self, Table};
use crate::{Console, DisplayHardware, FrameBuffer};

const COMMAND_TIMEOUT_US: u32 = 250_000;
const HOST_CONTROL_TIMEOUT_US: u32 = 150_000;

/// The interrupt at the end of a frame.
const FRAME_END: u32 = 1 << 1;

/// The panel's manufacturer in the low byte, its revision in the high byte.
#[derive(Clone, Copy, PartialEq, Eq)]
#[doc(alias = "GetDisplayLcdVendor")]
pub struct LcdVendor(pub u16);

impl LcdVendor {
    pub const JAPAN_DISPLAY: Self = Self(0x0010);
    pub const INNOLUX_1: Self = Self(0x0F20);
    pub const AUO_1: Self = Self(0x0F30);
    pub const INNOLUX_2: Self = Self(0x1020);
    pub const AUO_2: Self = Self(0x1030);
    pub const UNKNOWN_2: Self = Self(0x1040);
    /// The OLED panel of the Aula model.
    pub const AULA: Self = Self(0x2050);

    /// Takes the vendor out of the last word of the panel's identification.
    const fn from_response(word: u32) -> Self {
        let [manufacturer, _, revision, _] = word.to_le_bytes();
        if manufacturer == 0x10 {
            Self::JAPAN_DISPLAY
        } else {
            Self((revision as u16) << 8 | manufacturer as u16)
        }
    }
}

impl fmt::Debug for LcdVendor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LcdVendor({:#06x})", self.0)
    }
}

/// Which program sets the display up. Their sequences differ a little.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The boot loader and the crash screen of the secure monitor.
    BootLoader,
    /// The `boot` module.
    System,
}

/// The driver for the display.
#[derive(Debug)]
pub struct Display<H> {
    hardware: H,
    hardware_type: HardwareType,
    stage: Stage,
    frame_buffer: FrameBuffer,
    vendor: Option<LcdVendor>,
    is_initialized: bool,
}

impl<H: DisplayHardware> Display<H> {
    pub const fn new(
        hardware: H,
        hardware_type: HardwareType,
        stage: Stage,
        frame_buffer: FrameBuffer,
    ) -> Self {
        Self {
            hardware,
            hardware_type,
            stage,
            frame_buffer,
            vendor: None,
            is_initialized: false,
        }
    }

    /// Sets the panel that an earlier program found. The driver trusts it more
    /// than what the panel says.
    #[must_use]
    pub const fn with_vendor(mut self, vendor: LcdVendor) -> Self {
        self.vendor = Some(vendor);
        self
    }

    pub const fn hardware(&self) -> &H {
        &self.hardware
    }

    /// Returns nothing before the first use of the display.
    #[doc(alias = "GetDisplayLcdVendor")]
    pub const fn vendor(&self) -> Option<LcdVendor> {
        self.vendor
    }

    #[doc(alias = "IsDisplayInitialized")]
    pub const fn is_initialized(&self) -> bool {
        self.is_initialized
    }

    pub const fn frame_buffer_mut(&mut self) -> &mut FrameBuffer {
        &mut self.frame_buffer
    }

    /// Clears the picture and returns a console for it.
    #[doc(alias = "InitializeConsole")]
    pub fn console(&mut self) -> Console<'_> {
        Console::new(&mut self.frame_buffer)
    }

    /// Makes the display controller see what is in the frame buffer.
    pub fn flush(&self) {
        let pixels = bytemuck::cast_slice(self.frame_buffer.pixels());
        self.hardware.flush(pixels);
    }

    const fn is_mariko(&self) -> bool {
        matches!(self.hardware_type.soc_type(), SocType::Mariko)
    }

    const fn is_aula(&self) -> bool {
        matches!(self.hardware_type, HardwareType::Aula)
    }

    const fn select<T: Copy>(&self, erista: T, mariko: T) -> T {
        if self.is_mariko() { mariko } else { erista }
    }

    /// Turns the display on. The backlight stays off until [`Display::show`].
    #[doc(alias = "InitializeDisplay")]
    pub fn initialize(&mut self) {
        if self.is_initialized {
            return;
        }
        self.flush();
        self.enable_supply();
        self.enable_clocks();
        self.enable_pads();
        self.enable_panel_power();

        let hardware = &self.hardware;
        let mipi_cal = hardware.mipi_cal();
        mipi_cal.write(MIPI_BIAS_PAD_CFG2, 0);
        if self.is_mariko() {
            mipi_cal.write(MIPI_BIAS_PAD_CFG0, 0);
            hardware.apb_misc().write(apb_misc::GP_DSI_PAD_CONTROL, 0);
        }

        self.start_serial_interface();
        self.identify_panel();
        if self.stage == Stage::System && self.vendor != Some(LcdVendor::AULA) {
            self.connect_backlight();
        }
        self.start_panel();
        self.start_video();
        self.is_initialized = true;
    }

    fn enable_supply(&self) {
        const SD2: u8 = 0x18;
        const SD2_CONFIG: u8 = 0x1F;
        const LDO0_CONFIG: u8 = 0x23;

        const LDO0_ON: (u8, u8) = (LDO0_CONFIG, 0xD0);
        const SD2_VOLTAGE: (u8, u8) = (SD2, 0x3A);

        let writes: &[_] = match self.stage {
            _ if !self.is_mariko() => &[LDO0_ON],
            Stage::BootLoader => &[SD2_VOLTAGE, SD2_VOLTAGE, LDO0_ON],
            Stage::System => &[SD2_VOLTAGE, (SD2_CONFIG, 0x71), LDO0_ON],
        };
        self.hardware.write_pmic_registers(writes);
    }

    fn enable_clocks(&self) {
        let clk_rst = self.hardware.clk_rst();
        let on = |device: Device| device.value(Switch::Enable);
        let (pads, core) = (
            on(Device::MIPI_CAL) | on(Device::DSI),
            on(Device::HOST1X) | on(Device::DISP1),
        );
        clk_rst.write_fields(clkrst::RST_DEV_H_CLR, pads);
        clk_rst.write_fields(clkrst::CLK_ENB_H_SET, pads);
        clk_rst.write_fields(clkrst::RST_DEV_L_CLR, core);
        clk_rst.write_fields(clkrst::CLK_ENB_L_SET, core);

        clk_rst.write_fields(clkrst::CLK_ENB_X_SET, on(Device::UART_FST_MIPI_CAL));
        clk_rst.write_fields(
            clkrst::CLK_SOURCE_UART_FST_MIPI_CAL,
            clkrst::CLK_SOURCE_UART_FST_MIPI_CAL_UART_FST_MIPI_CAL_CLK_DIVISOR.value(10)
                | clkrst::CLK_SOURCE_UART_FST_MIPI_CAL_UART_FST_MIPI_CAL_CLK_SRC
                    .value(ClkSourceUartFstMipiCalClkSrc::PllpOut3),
        );
        clk_rst.write_fields(clkrst::CLK_ENB_W_SET, on(Device::DSIA_LP));
        clk_rst.write_fields(
            clkrst::CLK_SOURCE_DSIA_LP,
            clkrst::CLK_SOURCE_DSIA_LP_DSIA_LP_CLK_DIVISOR.value(10)
                | clkrst::CLK_SOURCE_DSIA_LP_DSIA_LP_CLK_SRC.value(ClkSourceDsiaLpClkSrc::PllpOut0),
        );
    }

    fn disable_clocks(&self) {
        let clk_rst = self.hardware.clk_rst();
        let on = |device: Device| device.value(Switch::Enable);
        let (pads, core) = (
            on(Device::MIPI_CAL) | on(Device::DSI),
            on(Device::HOST1X) | on(Device::DISP1),
        );
        clk_rst.write_fields(clkrst::RST_DEV_H_SET, pads);
        clk_rst.write_fields(clkrst::CLK_ENB_H_CLR, pads);
        clk_rst.write_fields(clkrst::RST_DEV_L_SET, core);
        clk_rst.write_fields(clkrst::CLK_ENB_L_CLR, core);
    }

    fn enable_pads(&self) {
        let pmc = self.hardware.pmc();
        let (first, second) = (
            IO_DPD_REQ_CODE.value(IoDpdCode::DpdOff),
            IO_DPD2_REQ_CODE.value(IoDpdCode::DpdOff),
        );
        match self.stage {
            Stage::BootLoader => {
                pmc.modify(IO_DPD_REQ, first);
                pmc.modify(IO_DPD2_REQ, second);
            }
            Stage::System => {
                pmc.write_fields(IO_DPD_REQ, first);
                pmc.write_fields(IO_DPD2_REQ, second);
            }
        }
    }

    fn enable_panel_power(&self) {
        let pinmux = self.hardware.pinmux();
        for pin in [
            AUX_NFC_EN,
            AUX_NFC_INT,
            AUX_LCD_BL_PWM,
            AUX_LCD_BL_EN,
            AUX_LCD_RST,
        ] {
            pinmux.clear_bits(pin, AUX_TRISTATE.mask());
        }

        let gpio = self.hardware.gpio();
        if self.is_aula() {
            gpio.set_bits(Port::V.config(), 0x4);
            gpio.set_bits(Port::V.output_enable(), 0x4);
        } else {
            gpio.set_bits(Port::I.config(), 0x3);
            gpio.set_bits(Port::I.output_enable(), 0x3);
            gpio.set_bits(Port::I.output(), 0x1);
            self.wait_ms(10);
            gpio.set_bits(Port::I.output(), 0x2);
            self.wait_ms(10);
            gpio.set_bits(Port::V.config(), 0x7);
            gpio.set_bits(Port::V.output_enable(), 0x7);
            gpio.set_bits(Port::V.output(), 0x2);
        }
    }

    fn start_serial_interface(&self) {
        let hardware = &self.hardware;
        let dsi = |table| write_table(hardware.dsi(), table);
        let phy_timing = self.select(tables::DSI_PHY_TIMING_ERISTA, tables::DSI_PHY_TIMING_MARIKO);

        write_table(
            hardware.clk_rst(),
            self.select(tables::PLLD01_ERISTA, tables::PLLD01_MARIKO),
        );
        write_table(hardware.dc(), tables::DC01);
        dsi(tables::DSI_INIT01);
        dsi(self.select(tables::DSI_INIT02_ERISTA, tables::DSI_INIT02_MARIKO));
        dsi(tables::DSI_INIT03);
        if self.stage == Stage::System {
            hardware.dsi().write(dsi::CONTROL, 0);
        }
        dsi(self.select(tables::DSI_INIT04_ERISTA, tables::DSI_INIT04_MARIKO));
        dsi(tables::DSI_INIT05);
        dsi(phy_timing);
        dsi(tables::DSI_INIT06);
        dsi(phy_timing);
        dsi(tables::DSI_INIT07);
        self.wait_ms(10);

        hardware.gpio().set_bits(Port::V.output(), 0x4);
        self.wait_ms(60);
    }

    fn identify_panel(&mut self) {
        let registers = self.hardware.dsi();
        let timing = if self.is_aula() { 0x40103 } else { 0x50204 };
        registers.write(dsi::BTA_TIMING, timing);
        self.send_and_wait(0x337);
        self.send_and_wait(0x406);

        registers.write(
            dsi::HOST_CONTROL,
            dsi::HOST_CONTROL_TX_TRIG_HOST
                | dsi::HOST_CONTROL_IMM_BTA
                | dsi::HOST_CONTROL_CS
                | dsi::HOST_CONTROL_ECC,
        );
        self.wait_while(HOST_CONTROL_TIMEOUT_US, || {
            registers.read(dsi::HOST_CONTROL) & dsi::HOST_CONTROL_IMM_BTA != 0
        });
        self.wait_ms(5);

        let [_, _, identification] = [(); 3].map(|()| registers.read(dsi::RD_DATA));
        let vendor = LcdVendor::from_response(identification);
        self.vendor.get_or_insert(vendor);
    }

    /// Lets the controller for pulse width modulation drive the pin of the
    /// backlight.
    fn connect_backlight(&self) {
        let gpio = self.hardware.gpio();
        gpio.clear_bits(Port::V.config(), 0x1);
        self.hardware.pinmux().write_fields(
            AUX_LCD_BL_PWM,
            AUX_LCD_BL_PWM_PM.value(AuxLcdBlPwmPm::Pwm0) | AUX_PUPD.value(AuxPupd::PullDown),
        );
        self.hardware.prepare_backlight();
    }

    fn start_panel(&self) {
        const EXIT_SLEEP: &[u32] = &[0x1105];
        const DISPLAY_ON: &[u32] = &[0x2905];
        const UNLOCK: &[u32] = &[0x439, 0x9483_FFB9];

        let start_first_revision = |power: &[u32]| {
            self.send(EXIT_SLEEP);
            self.wait_ms(180);
            self.send(UNLOCK);
            self.wait_ms(5);
            self.send(power);
            self.wait_ms(5);
            self.send(DISPLAY_ON);
        };
        match self.vendor.unwrap_or(LcdVendor(0)) {
            LcdVendor::JAPAN_DISPLAY => {
                self.send_all(tables::JDI_INIT);
                self.wait_ms(180);
                self.send_all(tables::JDI_INIT_END);
            }
            LcdVendor::INNOLUX_1 => start_first_revision(&[0x739, 0x7515_48B1, 0x14_3209]),
            LcdVendor::AUO_1 => start_first_revision(&[0x739, 0x7111_48B1, 0x14_3209]),
            LcdVendor::AULA => {
                self.send(EXIT_SLEEP);
                self.wait_ms(180);
                self.send(&[0xA015]);
                self.send(&[0x20_5315]);
                self.send(&[0x339, 0x51]);
                self.wait_ms(5);
                self.send(DISPLAY_ON);
            }
            _ => {
                self.send(EXIT_SLEEP);
                self.wait_ms(120);
                self.send(DISPLAY_ON);
            }
        }
        self.wait_ms(20);
    }

    fn start_video(&self) {
        let hardware = &self.hardware;
        write_table(
            hardware.clk_rst(),
            self.select(tables::PLLD02_ERISTA, tables::PLLD02_MARIKO),
        );
        write_table(hardware.dsi(), tables::DSI_INIT08);
        write_table(
            hardware.dsi(),
            self.select(tables::DSI_PHY_TIMING_ERISTA, tables::DSI_PHY_TIMING_MARIKO),
        );
        write_table(hardware.dsi(), tables::DSI_INIT09);
        hardware
            .dc()
            .write(dc::DISP_DISP_CLOCK_CONTROL, dc::shift_clk_divider(4));
        write_table(hardware.dsi(), tables::DSI_INIT10);
        self.wait_ms(10);

        for (register, value) in tables::MIPI_CAL01 {
            let is_bias = *register == MIPI_BIAS_PAD_CFG0;
            let value = match self.stage {
                Stage::System if is_bias => 0,
                _ => *value,
            };
            hardware.mipi_cal().write(*register, value);
        }
        self.calibrate();
        if self.is_mariko() {
            // Nintendo does it twice as well.
            self.calibrate();
        }
        self.wait_ms(10);

        write_table(hardware.dc(), tables::DC02);
        for (register, value) in tables::FRAME_BUFFER {
            let value = if *register == dc::WINBUF_START_ADDR {
                self.frame_buffer.device_address()
            } else {
                *value
            };
            hardware.dc().write(*register, value);
        }
        if self.vendor != Some(LcdVendor::AULA) {
            self.wait_ms(35);
        }
    }

    fn calibrate(&self) {
        let hardware = &self.hardware;
        write_table(
            hardware.mipi_cal(),
            self.select(tables::MIPI_CAL02_ERISTA, tables::MIPI_CAL02_MARIKO),
        );
        write_table(
            hardware.dsi(),
            self.select(tables::DSI_INIT11_ERISTA, tables::DSI_INIT11_MARIKO),
        );
        write_table(
            hardware.mipi_cal(),
            self.select(tables::MIPI_CAL03_ERISTA, tables::MIPI_CAL03_MARIKO),
        );
        write_table(hardware.mipi_cal(), tables::MIPI_CAL04);
    }

    /// Turns the backlight on, with a brightness in percent.
    #[doc(alias = "ShowDisplay")]
    pub fn show(&self, brightness: u32) {
        if self.vendor == Some(LcdVendor::AULA) {
            self.set_panel_brightness(brightness);
        } else {
            self.hardware.set_backlight(brightness);
        }
    }

    #[doc(alias = "EnableBacklightForVendor2050ForAula")]
    fn set_panel_brightness(&self, brightness: u32) {
        let (dc_registers, dsi_registers) = (self.hardware.dc(), self.hardware.dsi());
        let wait_for_frame_end = || {
            dc_registers.write(dc::CMD_INT_STATUS, FRAME_END);
            while dc_registers.read(dc::CMD_INT_STATUS) & FRAME_END != 0 {
                core::hint::spin_loop();
            }
        };

        dc_registers.write(dc::CMD_INT_ENABLE, FRAME_END);
        dsi_registers.write(dsi::VIDEO_MODE_CONTROL, 1);
        dsi_registers.write(dsi::VIDEO_MODE_CONTROL, 9);
        wait_for_frame_end();

        let value = 0x7FF * brightness / 100;
        dsi_registers.write(dsi::WR_DATA, 0x339);
        dsi_registers.write(dsi::WR_DATA, value & 0x700 | (value & 0xFF) << 16 | 0x51);
        wait_for_frame_end();

        dsi_registers.write(dsi::INCR_SYNCPT_CNTRL, 1);
        self.wait_ms(300);
        dsi_registers.write(dsi::INCR_SYNCPT_CNTRL, 0);
        self.wait_ms(300);

        dsi_registers.write(dsi::VIDEO_MODE_CONTROL, 0);
        dc_registers.write(dc::CMD_INT_ENABLE, 0);
        dc_registers.write(dc::CMD_INT_STATUS, FRAME_END);
    }

    /// Cuts the power of the display, whatever its state is.
    ///
    /// The crash screen does this before it sets the display up. The program
    /// that crashed can have used it.
    #[doc(alias = "FinalizeDisplay")]
    pub fn cut_power(&mut self) {
        self.enable_panel_power();
        let gpio = self.hardware.gpio();
        gpio.clear_bits(Port::V.output(), 0x1);
        self.disable_panel_power();
    }

    fn disable_panel_power(&mut self) {
        let gpio = self.hardware.gpio();
        gpio.clear_bits(Port::V.output(), 0x4);
        if self.vendor == Some(LcdVendor::AULA) {
            self.wait_ms(30);
        } else {
            self.wait_ms(10);
            gpio.clear_bits(Port::I.output(), 0x2);
            self.wait_ms(10);
            gpio.clear_bits(Port::I.output(), 0x1);
            self.wait_ms(10);
        }

        self.disable_clocks();
        let registers = self.hardware.dsi();
        registers.write(
            dsi::PAD_CONTROL_0,
            dsi::PAD_CONTROL_VS1_PULLDN_CLK
                | dsi::pad_control_vs1_pulldn(0xF)
                | dsi::PAD_CONTROL_VS1_PDIO_CLK
                | dsi::pad_control_vs1_pdio(0xF),
        );
        registers.write(dsi::POWER_CONTROL, 0);
        self.is_initialized = false;
    }

    /// Turns the display off in the way that the panel expects, as the `boot`
    /// module does.
    ///
    /// `frame_count` reads how many frames the display controller has shown,
    /// which is the sync point 9 of the host interface.
    #[doc(alias = "FinalizeDisplay")]
    pub fn shut_down(&mut self, mut frame_count: impl FnMut() -> u32) {
        if !self.is_initialized {
            return;
        }
        self.show(0);

        // Upstream writes these to the display controller as well, although
        // they are registers of the serial interface.
        let video_mode = dc_alias(dsi::VIDEO_MODE_CONTROL);
        let registers = self.hardware.dc();
        registers.write(video_mode, 1);
        registers.write(dc_alias(dsi::WR_DATA), 0x2805);

        let start = frame_count();
        while frame_count().wrapping_sub(start) < 5 {
            core::hint::spin_loop();
        }
        registers.write(dc::CMD_STATE_ACCESS, dc::READ_MUX | dc::WRITE_MUX);
        registers.write(video_mode, 0);
        write_table(registers, tables::DC_FINI01);
        self.wait_ms(40);

        write_table(
            self.hardware.clk_rst(),
            self.select(tables::PLLD01_ERISTA, tables::PLLD01_MARIKO),
        );
        write_table(self.hardware.dsi(), tables::DSI_FINI01);
        write_table(
            self.hardware.dsi(),
            self.select(tables::DSI_PHY_TIMING_ERISTA, tables::DSI_PHY_TIMING_MARIKO),
        );
        write_table(self.hardware.dsi(), tables::DSI_FINI02);

        self.stop_panel();
        self.disable_panel_power();
    }

    fn stop_panel(&self) {
        const ENTER_SLEEP: &[u32] = &[0x1005];

        let is_aula = self.vendor == Some(LcdVendor::AULA);
        if !is_aula {
            self.wait_ms(10);
        }
        let stop_second_revision = |power: &[u32]| {
            self.send(&[0x439, 0x9483_FFB9]);
            self.wait_ms(5);
            self.send(power);
            self.wait_ms(5);
        };
        match self.vendor.unwrap_or(LcdVendor(0)) {
            LcdVendor::JAPAN_DISPLAY => self.send_all(tables::JDI_FINI),
            LcdVendor::AUO_1 => {
                self.send_all(tables::AUO_FINI);
                self.wait_ms(5);
            }
            LcdVendor::INNOLUX_2 => {
                stop_second_revision(&[0xB39, 0x7515_48B1, 0x7114_3209, 0x11_5631]);
            }
            LcdVendor::AUO_2 => {
                stop_second_revision(&[0xB39, 0x7111_48B1, 0x7114_3209, 0x11_4D31]);
            }
            LcdVendor::UNKNOWN_2 => {
                stop_second_revision(&[0xB39, 0x7313_48B1, 0x7124_3209, 0x4C31]);
            }
            _ => {}
        }
        self.send(ENTER_SLEEP);
        self.wait_ms(if is_aula { 120 } else { 50 });
    }

    fn wait_ms(&self, ms: u32) {
        self.hardware.wait_us(ms * 1000);
    }

    fn wait_while(&self, timeout_us: u32, condition: impl Fn() -> bool) {
        let start = self.hardware.now_us();
        while self.hardware.now_us().wrapping_sub(start) < timeout_us && condition() {}
    }

    /// Sends a packet to the panel.
    fn send(&self, packet: &[u32]) {
        let registers = self.hardware.dsi();
        for word in packet {
            registers.write(dsi::WR_DATA, *word);
        }
        registers.write(dsi::TRIGGER, dsi::TRIGGER_HOST);
    }

    fn send_all(&self, packets: &[&[u32]]) {
        for packet in packets {
            self.send(packet);
        }
    }

    #[doc(alias = "WaitDsiTrigger")]
    fn send_and_wait(&self, word: u32) {
        self.send(&[word]);
        self.wait_while(COMMAND_TIMEOUT_US, || {
            self.hardware.dsi().read(dsi::TRIGGER) != 0
        });
        self.wait_ms(5);
    }
}

fn write_table<B: Block>(registers: &impl Registers<B>, table: Table<B>) {
    for (register, value) in table {
        registers.write(*register, *value);
    }
}

const fn dc_alias(register: ams_reg::Register<dsi::Dsi>) -> ams_reg::Register<dc::Dc> {
    ams_reg::Register::new(register.offset())
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use ams_dd::DataCache;
    use ams_exo_mock::{Block, Bus, Clock, Event};
    use ams_exo_soc::gpio::Gpio;
    use ams_tegra::apb_misc::ApbMisc;
    use ams_tegra::clkrst::ClkRst;
    use ams_tegra::mipi_cal::MipiCal;
    use ams_tegra::pinmux::Pinmux;
    use ams_tegra::pmc::Pmc;
    use ams_util::Timer;

    use super::*;
    use crate::frame_buffer::tests::frame_buffer;

    struct Hardware {
        bus: Bus,
        timer: Clock,
        clk_rst: Block<ClkRst>,
        pmc: Block<Pmc>,
        apb_misc: Block<ApbMisc>,
        pinmux: Block<Pinmux>,
        gpio: Block<Gpio>,
        mipi_cal: Block<MipiCal>,
        dc: Block<dc::Dc>,
        dsi: Block<dsi::Dsi>,
        pmic: Block<ClkRst>,
    }

    impl Timer for Hardware {
        fn now_us(&self) -> u32 {
            self.timer.now_us()
        }

        fn wait_us(&self, us: u32) {
            self.timer.wait_us(us);
        }
    }

    impl DataCache for Hardware {
        fn store(&self, _: &[u8]) {}

        fn flush(&self, _: &[u8]) {
            self.bus.mark("flush");
        }

        fn invalidate(&self, _: &mut [u8]) {}
    }

    impl DisplayHardware for Hardware {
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
        fn dc(&self) -> &impl Registers<dc::Dc> {
            &self.dc
        }
        fn dsi(&self) -> &impl Registers<dsi::Dsi> {
            &self.dsi
        }
        fn write_pmic(&self, register: u8, value: u8) {
            let value = u32::from(register) << 8 | u32::from(value);
            self.pmic.write(clkrst::RST_SOURCE, value);
        }
        fn prepare_backlight(&self) {
            self.bus.mark("prepare_backlight");
        }
    }

    fn display(
        hardware_type: HardwareType,
        stage: Stage,
        identification: u32,
    ) -> Display<Hardware> {
        let bus = Bus::new();
        let hardware = Hardware {
            timer: bus.timer(),
            clk_rst: bus.block("clk_rst"),
            pmc: bus.block("pmc"),
            apb_misc: bus.block("apb_misc"),
            pinmux: bus.block("apb_misc"),
            gpio: bus.block("gpio"),
            mipi_cal: bus.block("mipi_cal"),
            dc: bus.block("dc"),
            dsi: bus.block("dsi"),
            pmic: bus.block("pmic"),
            bus,
        };
        hardware.dsi.on_write(dsi::TRIGGER, |_| 0);
        hardware.dsi.on_write(dsi::HOST_CONTROL, |value| value & !8);
        hardware.dsi.preset(dsi::RD_DATA, identification);
        hardware.dc.on_write(dc::CMD_INT_STATUS, |_| 0);
        Display::new(hardware, hardware_type, stage, frame_buffer())
    }

    /// Hashes all writes with their addresses and all waits, so that one number
    /// covers the whole sequence.
    fn fingerprint(events: &[Event]) -> (usize, u64) {
        let words = events.iter().flat_map(|event| match *event {
            Event::Write(name, offset, value) => {
                let base = match name {
                    "clk_rst" => 0x6000_6000,
                    "pmc" => 0x7000_E400,
                    "apb_misc" => 0x7000_0000,
                    "gpio" => 0x6000_D000,
                    "mipi_cal" => 0x700E_3000,
                    "dc" => 0x5420_0000,
                    "dsi" => 0x5430_0000,
                    _ => 1,
                };
                [base + offset as u32, value]
            }
            Event::Wait(us) => [0, us],
            Event::Mark(_) => [2, 0],
        });
        let hash = words
            .flat_map(u32::to_le_bytes)
            .fold(0xCBF2_9CE4_8422_2325, |hash: u64, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3)
            });
        (events.len(), hash)
    }

    /// The numbers come from a build of upstream's driver for a computer.
    #[test]
    fn does_what_upstream_does() {
        #[rustfmt::skip]
        let consoles = [
            (HardwareType::Icosa, 0x00AB_0310, LcdVendor::JAPAN_DISPLAY,
             [(455, 0x678A_E274_3C72_C814), (456, 0x7E54_594E_66BA_A530), (483, 0x4A57_9748_8542_C374)]),
            (HardwareType::Icosa, 0x000F_0020, LcdVendor::INNOLUX_1,
             [(421, 0x0FD9_7BA1_F6A0_BA25), (422, 0xF819_0FB4_AD68_C195), (449, 0x7BAD_DE97_E864_1F75)]),
            (HardwareType::Iowa, 0x000F_0030, LcdVendor::AUO_1,
             [(460, 0x3CC6_1F1B_3719_8509), (461, 0x92D5_2E2E_A38C_03A1), (488, 0xD14D_89B7_BF70_3161)]),
            (HardwareType::Hoag, 0x0010_1120, LcdVendor::INNOLUX_2,
             [(451, 0x69D8_B478_2EBC_8295), (452, 0x4CFA_E6E1_2596_9FA5), (479, 0x3241_607B_FF2D_83A5)]),
            (HardwareType::Aula, 0x0020_0050, LcdVendor::AULA,
             [(451, 0x5C13_F88E_F5F7_1A62), (465, 0x24C4_113C_55CB_4CEF), (481, 0x9ECD_684E_773C_5FDC)]),
        ];
        for (hardware_type, identification, vendor, expected) in consoles {
            let mut display = display(hardware_type, Stage::BootLoader, identification);
            let mut events = Vec::new();
            let mut fingerprints = [(0, 0); 3];
            for (step, result) in fingerprints.iter_mut().enumerate() {
                match step {
                    0 => display.initialize(),
                    1 => display.show(100),
                    _ => display.cut_power(),
                }
                events.extend(display.hardware.bus.take());
                *result = fingerprint(&events);
            }
            assert_eq!(display.vendor(), Some(vendor));
            assert_eq!(fingerprints, expected, "{vendor:?}");
        }
    }

    #[test]
    fn trusts_a_known_panel() {
        let mut display = display(HardwareType::Icosa, Stage::BootLoader, 0x10);
        display.vendor = Some(LcdVendor::INNOLUX_2);
        display.initialize();
        assert_eq!(display.vendor(), Some(LcdVendor::INNOLUX_2));
        display.hardware.bus.take();
        display.initialize();
        assert!(display.hardware.bus.take().is_empty());
    }

    #[test]
    fn the_boot_module_has_its_own_values() {
        let mut display = display(HardwareType::Iowa, Stage::System, 0x0010_0030);
        display.hardware.pmc.preset(IO_DPD_REQ, 0x123);
        display.initialize();
        let events = display.hardware.bus.take();
        let has = |event| events.contains(&event);
        assert!(has(Event::Write("pmic", 0, 0x1F71)));
        assert!(has(Event::Write("pmc", IO_DPD_REQ.offset(), 1 << 30)));
        let bias = MIPI_BIAS_PAD_CFG0.offset();
        assert!(!has(Event::Write("mipi_cal", bias, 1)));
        let is_prepared = |event: &Event| *event == Event::Mark("prepare_backlight");
        let prepared = events.iter().position(is_prepared).unwrap();
        assert_eq!(
            events[prepared - 2..=prepared + 1],
            [
                Event::Write("gpio", Port::V.config().offset(), 0x6),
                Event::Write("apb_misc", AUX_LCD_BL_PWM.offset(), 0x5),
                Event::Mark("prepare_backlight"),
                Event::Write("dsi", dsi::WR_DATA.offset(), 0x1105),
            ]
        );

        let mut frames = 0..;
        display.shut_down(|| frames.next().unwrap());
        let writes = display.hardware.bus.take_writes();
        assert_eq!(frames.next(), Some(6));
        let sleep = writes.iter().position(|write| write.2 == 0x1005).unwrap();
        assert_eq!(writes[sleep - 2].2, 0x11_4D31);
        assert_eq!(
            writes.last(),
            Some(&("dsi", dsi::POWER_CONTROL.offset(), 0))
        );
        display.shut_down(|| unreachable!());
    }
}
