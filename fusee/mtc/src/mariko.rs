// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The training for Mariko.

mod timing;

use ams_exo_soc::fuse::{DramId, SocType};
use ams_reg::Registers;
use ams_tegra::Switch;
use ams_tegra::clkrst::{self, ClkSourceEmc2xClkSrc, Device, PllLock};
use ams_tegra::emc::{self, DbgWriteMux};
use ams_tegra::mc;

use crate::clock_tree::taps;
use crate::controller::{Clock, Controller, SetPoints, with_write_mux};
use crate::registers::{ChannelTrims, Trims};
use crate::tables::{self, Change};
use crate::training::Training;
use crate::{Error, TrainingHardware};
use timing::{Burst, Timing};

const WORDS: usize = 2 * size_of::<Timing>() / size_of::<u32>();

/// The timings, what the training found out about them, and what the memory
/// controller uses now.
#[doc(alias = "g_mtc_tables_buffer")]
#[derive(Debug)]
pub struct MemoryTraining {
    words: [u32; WORDS],
    state: State,
    #[doc(alias = "g_did_training_mariko")]
    has_run: bool,
}

impl MemoryTraining {
    pub const fn new() -> Self {
        Self {
            words: [0; WORDS],
            state: State {
                use_pllmb: false,
                has_pattern: false,
                use_second_set_point: false,
            },
            has_run: false,
        }
    }

    /// Trains the memory and lets it run at 1600 MHz. Returns false without a
    /// change if that has happened before.
    #[doc(alias = "DoMemoryTrainingMariko")]
    pub fn run(
        &mut self,
        hardware: &impl TrainingHardware,
        dram_id: DramId,
    ) -> Result<bool, Error> {
        tables::load(&mut self.words, &tables::mariko::BASE, changes(dram_id)?);
        self.train(hardware)
    }

    fn train(&mut self, hardware: &impl TrainingHardware) -> Result<bool, Error> {
        let controller = Controller::new(hardware, SocType::Mariko)?;
        let [at_204, at_1600] = speeds(&mut self.words);
        // The clock is only different if the training was done before.
        if hardware.clk_rst().read(clkrst::CLK_SOURCE_EMC) != at_204.clk_src_emc {
            return Ok(false);
        }
        let mut trainer = Trainer {
            controller,
            state: &mut self.state,
        };
        trainer.train(at_204, at_1600);
        trainer.change_speed(at_204, at_1600);
        self.has_run = true;
        Ok(true)
    }

    /// Goes back to 204 MHz if [`run`](Self::run) has changed the speed. The
    /// driver of the system takes the wrong speed for the current one otherwise.
    #[doc(alias = "RestoreMemoryClockRate")]
    #[doc(alias = "RestoreMemoryClockRateMariko")]
    pub fn restore_clock_rate(&mut self, hardware: &impl TrainingHardware) -> Result<(), Error> {
        if self.has_run {
            let controller = Controller::new(hardware, SocType::Mariko)?;
            let [at_204, at_1600] = speeds(&mut self.words);
            let mut trainer = Trainer {
                controller,
                state: &mut self.state,
            };
            trainer.change_speed(at_1600, at_204);
        }
        Ok(())
    }
}

impl Default for MemoryTraining {
    fn default() -> Self {
        Self::new()
    }
}

#[doc(alias = "GetEmcDvfsTimingTables")]
fn changes(dram_id: DramId) -> Result<&'static [Change], Error> {
    use tables::mariko as table;

    // Upstream has other names for the memories from 29 on in this place.
    match dram_id.0 {
        3 | 5 | 6 => Ok(table::H1Y4GB01),
        7 => Ok(table::S4GB01),
        8 | 12 => Ok(table::S4GB03),
        9 | 13 => Ok(table::S8GB03),
        10 | 14 => Ok(table::H4GB03),
        11 | 15 => Ok(table::M4GB03),
        16 => Ok(table::S4GBY01),
        17 | 19 | 24 => Ok(&[]),
        18 | 23 | 28 => Ok(table::S1Y8GBX03),
        20..=22 | 29..=31 => Ok(table::S1Z4GB01),
        25..=27 => Ok(table::M1Y4GB01),
        32..=34 => Ok(table::M1A4GB01),
        id => Err(Error::UnknownMemory(id)),
    }
}

fn speeds(words: &mut [u32; WORDS]) -> &mut [Timing; 2] {
    let timings = bytemuck::cast_slice_mut(words).as_mut_array();
    timings.expect("the words are for two timings")
}

/// What the memory controller uses now. This has to stay the same between the
/// training and the way back to the slow speed.
#[derive(Debug)]
struct State {
    /// The PLL that the next clock comes from.
    #[doc(alias = "g_next_pll")]
    use_pllmb: bool,
    #[doc(alias = "g_did_first_training")]
    has_pattern: bool,
    /// The memory has two sets of mode registers. One of them is in use, so the
    /// settings for the next clock go to the other one.
    #[doc(alias = "g_fsp_for_next_freq")]
    use_second_set_point: bool,
}

struct Trainer<'a, H> {
    controller: Controller<'a, H>,
    state: &'a mut State,
}

impl<H: TrainingHardware> Trainer<'_, H> {
    /// Finds the delays for `next` and returns to the clock of `now`.
    #[doc(alias = "TrainFreq")]
    fn train(&mut self, now: &mut Timing, next: &mut Timing) {
        let clock = self.prepare_clock(now, next);
        let controller = &self.controller;
        if !self.state.has_pattern {
            controller.write_pattern(next.training_pattern);
            self.state.has_pattern = true;
        }
        let misc = next.burst.training_read_ctrl_misc & 0xFFFF_0000 | 0x1000;
        controller.emc().write(emc::TRAINING_QUSE_CTRL_MISC, misc);

        if next.trained == 0 && next.needs_training != Training::NONE {
            // There is no training for QUSE on this SoC.
            let needed = next.needs_training.without(Training::ANY_QUSE);
            for training in needed.runs(self.controller.ranks) {
                self.change_clock(now, next, training, clock);
                self.clean_shadow_registers(now, next);
            }
            next.trained = 1;
        }
        if now.clock().needs_pll_change(next.clock()) {
            self.state.use_pllmb = !self.state.use_pllmb;
        }
    }

    #[doc(alias = "Dvfs")]
    fn change_speed(&mut self, now: &mut Timing, next: &mut Timing) {
        let clock = self.prepare_clock(now, next);
        self.change_clock(now, next, Training::NONE, clock);
    }

    /// Starts a PLL for the clock of `next` if necessary. Returns the value for
    /// `CLK_SOURCE_EMC`.
    fn prepare_clock(&mut self, now: &Timing, next: &Timing) -> Clock {
        use ClkSourceEmc2xClkSrc::{PllmOut0, PllmUd, PllmbOut0, PllmbUd, PllpOut0, PllpUd};

        if matches!(next.clock().source(), PllpOut0 | PllpUd) {
            return next.clock();
        }
        if now.clock().needs_pll_change(next.clock()) {
            // A running PLL has to stay as it is, so take the other one.
            match now.clock().source() {
                PllmbUd | PllmbOut0 => self.state.use_pllmb = false,
                PllmUd | PllmOut0 => self.state.use_pllmb = !self.state.use_pllmb,
                _ => {}
            }
            self.start_pll(next);
        }
        next.clock().with_pll(self.state.use_pllmb)
    }

    #[doc(alias = "ProgramPllm")]
    fn start_pll(&self, next: &Timing) {
        const SPREAD_ENABLE: u32 = 1 << 30;

        let clk_rst = self.controller.hardware.clk_rst();
        let spreads = next.pll_en_ssc & 1 != 0;
        if self.state.use_pllmb {
            let dividers = clkrst::PLLMB_BASE_PLLMB_DIVM.value(next.pllmb_divm & 0xFF)
                | clkrst::PLLMB_BASE_PLLMB_DIVN.value(next.pllmb_divn & 0xFF)
                | clkrst::PLLMB_BASE_PLLMB_DIVP_B01.value(next.pllmb_divp & 1);
            clk_rst.write_fields(clkrst::PLLMB_BASE, dividers);
            clk_rst.read(clkrst::PLLMB_BASE);
            clk_rst.set_bits(clkrst::PLLMB_MISC1, 1 << 28);
            if spreads {
                clk_rst.write(clkrst::PLLMB_SS_CFG, next.pllmb_ss_cfg);
                clk_rst.write(clkrst::PLLMB_SS_CTRL1, next.pllmb_ss_ctrl1);
                clk_rst.write(clkrst::PLLMB_SS_CTRL2, next.pllmb_ss_ctrl2);
            } else {
                clk_rst.write(clkrst::PLLMB_SS_CFG, next.pllmb_ss_cfg & !SPREAD_ENABLE);
                clk_rst.write(clkrst::PLLMB_SS_CTRL2, next.pllmb_ss_ctrl2 & 0xFFFF);
            }
            let enable = clkrst::PLLMB_BASE_PLLMB_ENABLE.value(Switch::Enable);
            clk_rst.modify(clkrst::PLLMB_BASE, enable);
            let locked = clkrst::PLLMB_BASE_PLLMB_LOCK.value(PllLock::Lock);
            while !clk_rst.has(clkrst::PLLMB_BASE, locked) {}
        } else {
            let dividers = clkrst::PLLM_BASE_PLLM_DIVM.value(next.pllmb_divm & 0xFF)
                | clkrst::PLLM_BASE_PLLM_DIVN.value(next.pllmb_divn & 0xFF)
                | clkrst::PLLM_BASE_PLLM_DIVP_B01.value(next.pllmb_divp & 1);
            clk_rst.write_fields(clkrst::PLLM_BASE, dividers);
            clk_rst.read(clkrst::PLLM_BASE);
            let detect_lock = clkrst::PLLM_MISC2_PLLM_EN_LCKDET.value(Switch::Enable);
            clk_rst.modify(clkrst::PLLM_MISC2, detect_lock);
            if spreads {
                clk_rst.write(clkrst::PLLM_SS_CFG, next.pllm_ss_cfg);
                clk_rst.write(clkrst::PLLM_SS_CTRL1, next.pllm_ss_ctrl1);
                clk_rst.write(clkrst::PLLM_SS_CTRL2, next.pllm_ss_ctrl2);
            } else {
                clk_rst.write(clkrst::PLLM_SS_CFG, next.pllm_ss_cfg & !SPREAD_ENABLE);
                clk_rst.write(clkrst::PLLM_SS_CTRL2, next.pllm_ss_ctrl2 & 0xFFFF);
            }
            let enable = clkrst::PLLM_BASE_PLLM_ENABLE.value(Switch::Enable);
            clk_rst.modify(clkrst::PLLM_BASE, enable);
            let locked = clkrst::PLLM_BASE_PLLM_LOCK.value(PllLock::Lock);
            while !clk_rst.has(clkrst::PLLM_BASE, locked) {}
        }
    }

    /// Turns off the PLLs that `clock` does not come from.
    #[doc(alias = "PllDisable")]
    fn stop_unused_pll(&self, clock: Clock) {
        use ClkSourceEmc2xClkSrc::{PllmOut0, PllmUd, PllmbOut0, PllmbUd};

        let clk_rst = self.controller.hardware.clk_rst();
        if !matches!(clock.source(), PllmbOut0 | PllmbUd) {
            let disable = clkrst::PLLMB_BASE_PLLMB_ENABLE.value(Switch::Disable);
            clk_rst.modify(clkrst::PLLMB_BASE, disable);
        }
        if !matches!(clock.source(), PllmOut0 | PllmUd) {
            let disable = clkrst::PLLM_BASE_PLLM_ENABLE.value(Switch::Disable);
            clk_rst.modify(clkrst::PLLM_BASE, disable);
        }
    }

    /// Runs `write` while writes go straight to the registers in use. `debug` is
    /// the value of `DBG` for the time after it.
    #[doc(alias = "SetShadowBypass")]
    fn directly(&self, debug: u32, write: impl FnOnce(&H::Emc)) {
        let emc = self.controller.emc();
        emc.write(emc::DBG, with_write_mux(debug, DbgWriteMux::Active));
        write(emc);
        emc.write(emc::DBG, debug);
    }

    #[doc(alias = "ChangeDllSrc")]
    fn set_dll_clock(&self, timing: &Timing, clock: Clock) {
        let clk_rst = self.controller.hardware.clk_rst();
        clk_rst.write(
            clkrst::CLK_SOURCE_EMC_DLL,
            clock.dll_source(timing.dll_clk_src),
        );
        let switch = if timing.clk_out_enb_x_0_clk_enb_emc_dll & 1 != 0 {
            Switch::Enable
        } else {
            Switch::Disable
        };
        clk_rst.modify(clkrst::CLK_OUT_ENB_X, Device::EMC_DLL.value(switch));
        clk_rst.read(clkrst::CLK_OUT_ENB_X);
    }

    /// Locks the DLL to the next clock.
    #[doc(alias = "DllPrelock")]
    fn lock_dll(&self, next: &Timing, is_training: bool, clock: Clock) {
        const LOCKED: u32 = 1 << 2;

        let controller = &self.controller;
        let emc = controller.emc();
        emc.write(
            emc::CFG_DIG_DLL,
            emc.read(emc::CFG_DIG_DLL) & 0xFFFF_FFE4 | 0x8,
        );
        controller.update_timing();
        let config = emc.read(emc::CFG_DIG_DLL) & 0xFFFF_F824;
        emc.write(emc::CFG_DIG_DLL, config | 0x3C8);
        controller.update_timing();
        controller.wait_for(emc::CFG_DIG_DLL, 1, false);

        emc.write(emc::PMACRO_DLL_CFG_0, next.burst.pmacro_dll_cfg_0);
        let config = self.dll_config(next.burst.pmacro_dll_cfg_1);
        emc.write(emc::PMACRO_DLL_CFG_1, config);
        controller.update_timing();
        self.set_dll_clock(next, clock);
        controller.hardware.wait_us(2);
        emc.set_bits(emc::CFG_DIG_DLL, 1);
        controller.update_timing();
        controller.wait_for(emc::CFG_DIG_DLL, 1, true);
        controller.wait_for(emc::DIG_DLL_STATUS, LOCKED, true);

        if is_training {
            let mux = emc::DBG_WRITE_MUX;
            emc.modify(emc::DBG, mux.value(DbgWriteMux::Active));
            emc.clear_bits(emc::CFG_DIG_DLL, 1);
            emc.modify(emc::DBG, mux.value(DbgWriteMux::Assembly));
            controller.wait_for(emc::CFG_DIG_DLL, 1, false);
        }
        emc.read(emc::PMACRO_DIG_DLL_STATUS_0);
    }

    /// Returns `value` for `PMACRO_DLL_CFG_1` with the selected clock of the DLL.
    fn dll_config(&self, value: u32) -> u32 {
        let current = self.controller.emc().read(emc::PMACRO_DLL_CFG_1);
        value & !DLL_CLOCK_SELECT | current & DLL_CLOCK_SELECT
    }

    /// Queues new voltages for the termination if the memory crosses the speed
    /// that needs them. This happens `before` and after the change of the clock.
    #[doc(alias = "DvfsPowerRampDown")]
    fn change_termination(&self, now: &Timing, next: &Timing, goes_back: bool, before: bool) {
        const FAST_KHZ: u32 = 407_997;

        let (from, to) = if goes_back { (next, now) } else { (now, next) };
        let speeds_up = match (from.rate_khz >= FAST_KHZ, to.rate_khz >= FAST_KHZ) {
            (false, true) => true,
            (true, false) => false,
            _ => return,
        };
        let register = emc::PMACRO_VTTGEN_CTRL_1;
        let current = self.controller.emc().read(register);
        let set = |voltage, wait| {
            let value = current & 0xFFFF_03FF | (voltage & 0x3F) << 10;
            self.controller.queue(register, value, wait);
        };
        let wait = (1000 * next.src_clock_div).div_ceil(from.period());
        match (next.vtt_vdda_dual_channel != 0, speeds_up, before) {
            (false, _, _) => set(next.vtt_vdda_ctrl_0, 0),
            (true, false, true) => {}
            (true, false, false) => {
                set(to.vtt_vdda_ctrl_4, wait);
                set(to.vtt_vdda_ctrl_0, 2 * wait);
            }
            (true, true, true) => {
                set(next.vtt_vdda_ctrl_1, wait);
                set(next.vtt_vdda_ctrl_2, wait);
            }
            (true, true, false) => {
                set(next.vtt_vdda_ctrl_3, wait);
                set(next.vtt_vdda_ctrl_0, wait);
            }
        }
    }

    /// Queues the steps that turn the pads off. Returns the time for them in
    /// picoseconds.
    fn ramp_down(&self, from: &Timing, ramp: Ramp) -> u32 {
        let queue = |register, value, wait| self.controller.queue(register, value, wait);
        let burst = &from.burst;
        let period = from.period();
        let steps = ramp.step_ps() / period;
        let bricks = burst.pmacro_brick_ctrl_rfu1;

        let command_pads = burst.pmacro_cmd_pad_tx_ctrl | 1 << 26;
        queue(emc::PMACRO_CMD_PAD_TX_CTRL, command_pads, 0);
        queue(emc::FBIO_CFG5, burst.fbio_cfg5 | 1 << 8, 12);
        let mut time = if from.rate_khz > 1_150_747 || ramp.is_always_long() {
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks & 0xFEED_FEED, steps + 1);
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks & 0xFE40_FE40, steps + 1);
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks & 0xF800_F800, steps + 1);
            3 * ramp.step_ps() + 12 * period
        } else {
            queue(
                emc::PMACRO_BRICK_CTRL_RFU1,
                bricks & 0xF800_F800,
                steps + 20,
            );
            ramp.step_ps() + 32 * period
        };
        if from.rate_khz > 600_240 || ramp.is_always_long() {
            queue(emc::INTSTATUS, 0, steps + 1);
            time += 2 * ramp.step_ps();
        }
        time
    }

    /// Queues the steps that turn the pads on again. Returns the time for them
    /// in picoseconds.
    #[doc(alias = "DvfsPowerRampUp")]
    fn ramp_up(&self, burst: &Burst, period: u32, ramp: Ramp) -> u32 {
        let queue = |register, value, wait| self.controller.queue(register, value, wait);
        let steps = ramp.step_ps() / period;
        let bricks = burst.pmacro_brick_ctrl_rfu1;
        let fbio = burst.fbio_cfg5 & !(1 << 8);

        let time = if period < 869 || ramp.is_always_long() {
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks & 0xFE40_FE40, steps + 1);
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks & 0xFEED_FEED, steps + 1);
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks, steps + 1);
            queue(emc::FBIO_CFG5, fbio, steps + 10);
            4 * ramp.step_ps() + 10 * period
        } else if period > 1665 {
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks | 0x0000_0600, 0);
            queue(emc::FBIO_CFG5, fbio, 12);
            12 * period
        } else {
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks | 0x0600_0600, steps + 1);
            queue(emc::FBIO_CFG5, fbio, steps + 10);
            ramp.step_ps() + 10 * period
        };
        let command_pads = burst.pmacro_cmd_pad_tx_ctrl & !(1 << 26);
        queue(emc::PMACRO_CMD_PAD_TX_CTRL, command_pads, 5);
        time
    }

    /// Lets the memory run with `next`. For a training it returns to the clock
    /// of `now` at the end, with the results in `next`.
    #[doc(alias = "FreqChange")]
    fn change_clock(
        &mut self,
        now: &mut Timing,
        next: &mut Timing,
        training: Training,
        clock: Clock,
    ) {
        /// The least time that the change has to take, in picoseconds.
        const RAMP_PS: u32 = 1_001_000;
        /// With this bit in `misc_cfg_1`, the calibration pads stay on.
        const KEEPS_PADS: u32 = 0x20;
        const VREF_GENERATORS: u32 = 1 << 0 | 1 << 10;

        let hardware = self.controller.hardware;
        let clk_rst = hardware.clk_rst();
        let controller = &self.controller;
        let emc = controller.emc();
        let queue = |register, value, wait| controller.queue(register, value, wait);
        let active = |debug| with_write_mux(debug, DbgWriteMux::Active);

        let is_training = training.has(Training::ANY_COMMAND.or(Training::ANY_DATA));
        let trains_command = training.has(Training::ANY_COMMAND);
        let trains_second_rank = training.has(Training::SECOND_RANK);
        let has_two_ranks = controller.ranks == 2;
        // Both ranks need the same resistor to calibrate.
        let shares_resistor = now.burst.zcal_wait_cnt >> 31 != 0;
        let calibrated_ranks = if has_two_ranks && !shares_resistor {
            0
        } else {
            2 << 30
        };

        let (period, next_period) = (now.period(), next.period());
        let is_early = next_period <= next.zqcal_before_cc_cutoff;
        let ramp = Ramp(next.misc_cfg_1);
        let ramp_back = Ramp(now.misc_cfg_1);
        let clamps_pads = next.misc_cfg_1 & KEEPS_PADS == 0;
        self.state.use_second_set_point = !self.state.use_second_set_point;

        let debug = emc.read(emc::DBG);
        let debug_shadow = with_write_mux(debug, DbgWriteMux::Assembly);
        let pins = emc.read(emc::PIN);
        let pipe_clock = emc.read(emc::CFG_PIPE_CLK);
        let config = next.burst.cfg & 0x0FFF_FFFF;
        let sel_dpd_ctrl = next.emc_sel_dpd_ctrl & 0xFFFF_FEC3;

        controller.disable_dll();
        let auto_cal = next.emc_auto_cal_config & 0x7FFF_F9FF | 0x600;
        emc.write(emc::AUTO_CAL_CONFIG, auto_cal);
        emc.read(emc::AUTO_CAL_CONFIG);
        self.directly(debug, |emc| {
            emc.write(emc::CFG, config);
            emc.write(emc::SEL_DPD_CTRL, sel_dpd_ctrl);
        });

        let mut has_drifted = false;
        if !is_training && next.periodic_training != 0 {
            controller.wait_for_awake_memory();
            let known = (now.periodic_training != 0).then_some(now.averages.delays);
            let drift = controller.measure_drift(now.oscillators(), known, next.delays());
            has_drifted = taps(drift, next.rate_khz) > next.tree_margin;
        }

        emc.write(emc::INTSTATUS, 0x10);
        let mut enables_vref = false;
        self.directly(debug, |emc| {
            emc.write(emc::CFG, config);
            emc.write(emc::SEL_DPD_CTRL, sel_dpd_ctrl);
            emc.write(emc::CFG_PIPE_CLK, pipe_clock | 1);
            let no_ramp = next.emc_fdpd_ctrl_cmd_no_ramp;
            emc.write(emc::FDPD_CTRL_CMD_NO_RAMP, no_ramp & !1);
            if next.pllm_misc1_0_pllm_clamp_ph90 != 0 {
                clk_rst.clear_bits(clkrst::PLLM_MISC1, PLLM_CLAMP);
            }

            // Turn on the generators of the reference voltage that are off.
            let pads = now.burst.pmacro_data_pad_tx_ctrl;
            let next_pads = next.burst.pmacro_data_pad_tx_ctrl;
            if next_pads & !pads & VREF_GENERATORS != 0 {
                let pads = pads & !VREF_GENERATORS | next_pads & VREF_GENERATORS;
                emc.write(emc::PMACRO_DATA_PAD_TX_CTRL, pads);
                enables_vref = true;
            }
        });
        if enables_vref {
            hardware.wait_us(1);
        }
        if clamps_pads {
            self.directly(debug_shadow, |emc| {
                let pads = emc.read(emc::XM2COMPPADCTRL);
                for bits in [0x0800_0000, 0x1800_0000, 0x3800_0000] {
                    emc.write(emc::XM2COMPPADCTRL, pads | bits);
                    hardware.wait_us(1);
                }
            });
        }

        if next.burst.cfg_dig_dll & 1 != 0 {
            self.directly(debug_shadow, |emc| {
                emc.clear_bits(emc::PMACRO_DLL_CFG_1, DLL_CLOCK_SELECT);
                emc.read(emc::PMACRO_DLL_CFG_1);
            });
            emc.read(emc::DBG);
            self.lock_dll(next, is_training, clock);
        } else {
            controller.disable_dll();
        }

        emc.write(emc::AUTO_CAL_CONFIG, auto_cal);
        self.directly(debug, |_| {
            controller.write_auto_cal_configs(&next.emc_auto_cal_configs);
        });
        emc.write(emc::AUTO_CAL_CONFIG, auto_cal | 1);
        emc.clear_bits(emc::CFG, 1 << 28);
        emc.write(emc::CFG_2, next.emc_cfg_2);

        let zcal_interval = now.burst.zcal_interval & 0xFF00_0000;
        let current_pins = emc.read(emc::PIN);
        if trains_command && has_two_ranks {
            emc.write(emc::PIN, current_pins | 7);
        }
        let set_points = SetPoints::new(
            next.emc_mrw3,
            self.state.use_second_set_point,
            controller.ranks,
            training,
        );
        emc.write(emc::MRW3, set_points.write);
        emc.write(emc::MRW, next.emc_mrw);
        emc.write(emc::MRW2, next.emc_mrw2);

        let termination = emc.read(emc::PMACRO_VTTGEN_CTRL_1) & 0xFC00;
        for (register, value) in next.settings(training).iter() {
            let value = match register {
                emc::CFG => value & 0x0FFF_FFFF,
                emc::ZCAL_INTERVAL => 0,
                emc::PMACRO_BRICK_CTRL_RFU1 => value & 0xF800_F800,
                emc::PMACRO_CMD_PAD_TX_CTRL => value | 1 << 26,
                emc::PMACRO_AUTOCAL_CFG_COMMON => value | 1 << 16,
                emc::PMACRO_DLL_CFG_1 => self.dll_config(value),
                emc::TRAINING_CTRL if trains_second_rank => value | 1 << 14,
                emc::PMACRO_VTTGEN_CTRL_1 => value & 0xFFFF_03FF | termination,
                _ => value,
            };
            emc.write(register, value);
        }
        let run_clocks = if is_training {
            now.run_clocks
        } else {
            next.run_clocks
        };
        emc.write(emc::MRW, 23 << 16 | run_clocks & 0xFF);

        controller.write_channels(&next.burst_channels);
        controller.write_channels(&next.vref_channels);
        if is_training {
            controller.write_channels(&next.training_channels);
        }
        let (trims, trim_channels) = if has_drifted {
            compensate(next)
        } else {
            (next.trims, next.trim_channels)
        };
        controller.write_channels(&trim_channels);
        for (register, value) in trims.iter() {
            emc.write(register, value);
        }

        if is_training {
            if training.has(Training::WRITE) && next.periodic_training != 0 {
                controller.measure_delays(now.oscillators(), next.delays());
            }
        } else {
            controller.write_mc(next.arbiter.iter());
            if next.rate_khz < now.rate_khz {
                controller.write_mc(next.latency_allowance.iter());
            }
        }
        if !ramp.is_needed() {
            let bricks = next.burst.pmacro_brick_ctrl_rfu1;
            emc.write(emc::PMACRO_BRICK_CTRL_RFU1, bricks);
            let command_pads = next.burst.pmacro_cmd_pad_tx_ctrl;
            emc.write(emc::PMACRO_CMD_PAD_TX_CTRL, command_pads);
        }
        emc.write(emc::CFG_PIPE_CLK, 1);
        let no_ramp = next.emc_fdpd_ctrl_cmd_no_ramp;
        emc.write(emc::FDPD_CTRL_CMD_NO_RAMP, no_ramp & !1);

        emc.write(emc::ZCAL_INTERVAL, zcal_interval);
        let zcal_wait_count = next.burst.zcal_wait_cnt & !0x7FF | 1;
        emc.write(emc::ZCAL_WAIT_CNT, zcal_wait_count);
        emc.write(emc::DBG, debug | 1 << 30 | 1 << 1);
        emc.write(emc::ZCAL_INTERVAL, zcal_interval);
        emc.write(emc::DBG, debug);

        let mut queue_debug = debug;
        if is_training {
            self.directly(debug, |emc| {
                let common = next.burst.pmacro_autocal_cfg_common;
                emc.write(emc::PMACRO_AUTOCAL_CFG_COMMON, common | 1 << 16);
                if trains_command {
                    emc.write(emc::FBIO_CFG5, now.burst.fbio_cfg5 | 1 << 27);
                }
            });
            if next.emc_fbio_cfg7 == 6 {
                queue(emc::CFG_SYNC, 1, 0);
            }
            queue_debug = debug & 0xF3FF_FFFF | 1 << 26;
            queue(emc::DBG, queue_debug, 0);
            queue_debug |= 1 << 30;
        }

        queue(emc::SELF_REF, 0x101, 0);
        if !trains_command && is_early {
            let mode_registers = |burst: &Burst| [burst.mrw6, burst.mrw14, burst.mrw7, burst.mrw15];
            let (now, next) = (mode_registers(&now.burst), mode_registers(&next.burst));
            controller.queue_mode_registers(set_points.write, now, next);
            queue(emc::ZQ_CAL, calibrated_ranks | 1, 0);
        }
        if is_training {
            queue(emc::DBG, queue_debug, 0);
        }
        let precharge = 1000 * now.dram.t_rp / period;
        if trains_command {
            let mode = now.burst.pmacro_data_rx_term_mode;
            queue(emc::PMACRO_DATA_RX_TERM_MODE, mode & 0xFFFF_FCCC, 0);
            if has_two_ranks && trains_second_rank {
                queue(emc::MRW3, set_points.select | 8, precharge);
                queue(emc::MRW3, set_points.enable_command_training | 8, 0);
            } else {
                queue(emc::MRW3, set_points.enable_command_training | 8, precharge);
            }
            let control = next.emc_tr_ctrl_0 & 0x3F_1000 | 0x100_012A;
            queue(emc::TR_CTRL_0, control, 0);
            queue(emc::INTSTATUS, 0, 1_000_000 / period);
        } else {
            queue(emc::MRW3, set_points.select | 8, precharge);
            let wait = (1000 * next.dram.t_fc_lpddr4 / period)
                .max(14_000 / period)
                .max(10);
            queue(emc::INTSTATUS, 0, wait);
        }
        let refresh = if next.cya_allow_ref_cc != 0 {
            (4000 * now.dram.t_rfc + 1000 * now.dram.t_rp) / period
        } else {
            0
        };
        queue(emc::PIN, pins & !7, 30 + refresh);

        queue(emc::CFG_SYNC, 1, 0);
        if !ramp.is_needed() {
            let fbio = emc.read(emc::FBIO_CFG5);
            queue(emc::FBIO_CFG5, fbio & !(1 << 27), 12);
        }
        let changes_termination = next.misc_cfg_2 & 0x10 == 0;
        queue(emc::DBG, active(queue_debug & !(1 << 30)), 0);
        if changes_termination {
            self.change_termination(now, next, false, true);
        }
        queue(emc::DBG, active(queue_debug | 1 << 30), 0);
        let mut ramp_time = 0;
        if ramp.is_needed() {
            ramp_time += self.ramp_down(now, ramp);
        }

        queue(emc::STALL_THEN_EXE_AFTER_CLKCHANGE, 1, 0);
        queue(emc::INTSTATUS, 0, next.clkchange_delay);
        queue(emc::DBG, active(queue_debug & !(1 << 30)), 0);
        if changes_termination {
            self.change_termination(now, next, false, false);
        }
        if is_training {
            queue(emc::DBG, active(queue_debug | 1 << 30), 0);
        }
        let mut ramp_up_time = 0;
        if ramp.is_needed() {
            ramp_up_time = self.ramp_up(next.settings(training), next_period, ramp);
            ramp_time += ramp_up_time;
        }
        let waits_for_ramp = ramp_up_time < RAMP_PS && now.ramp_wait != next.ramp_wait;
        let wait_for_ramp = || {
            if waits_for_ramp {
                let wait = 1 + (RAMP_PS - ramp_up_time) / next_period;
                queue(emc::INTSTATUS, 0, wait);
            }
        };
        wait_for_ramp();
        if ramp.is_needed() {
            queue(emc::DBG, queue_debug, 0);
        } else {
            queue(emc::FBIO_CFG5, emc.read(emc::FBIO_CFG5), 0);
            queue(emc::DBG, queue_debug, 12);
        }

        let all_ranks = if has_two_ranks { 7 } else { 1 };
        let ranks = match (trains_command, has_two_ranks, trains_second_rank) {
            (false, _, _) => all_ranks,
            (true, false, _) => 0,
            (true, true, false) => 6,
            (true, true, true) => 5,
        };
        let idle_pins = next.idle_pins(pins);
        queue(emc::PIN, idle_pins | ranks, 0);

        let refresh_ranks = if has_two_ranks { 0 } else { 2 << 30 };
        let leave_power_down = (1000 * next.dram.t_pdex).div_ceil(next_period);
        if !trains_command {
            let (set_point_time, latch_time) = if is_early {
                (1000 * next.dram.t_fc_lpddr4, ramp_time / next_period)
            } else {
                (0, leave_power_down)
            };
            let calibration = next.t_zqcal_lpddr4 / next_period;
            let latch_wait = (next.t_zqcal_lpddr4 - set_point_time) / next_period;
            // The memory has to be awake for this time before a calibration.
            let settle = 14_000_u32.div_ceil(next_period).max(10);
            let refresh = |wait| {
                if !is_training {
                    let set_point = set_points.select & 0xFFFF_FFF7 | 0xC00_0000;
                    queue(emc::MRW3, set_point | next.misc_cfg_2 & 8, wait);
                    queue(emc::SELF_REF, 0, 0);
                    queue(emc::REF, refresh_ranks, 0);
                }
            };
            if !is_early {
                queue(emc::ZQ_CAL, calibrated_ranks | 1 << 0, leave_power_down);
            }
            if has_two_ranks && shares_resistor {
                let wait = (latch_wait + leave_power_down).saturating_sub(latch_time);
                queue(emc::ZQ_CAL, 2 << 30 | 1 << 1, wait);
                queue(emc::ZQ_CAL, 1 << 30 | 1 << 0, 0);
                refresh(0);
                let latch = 30_000_u32.div_ceil(next_period).max(8) + 1;
                queue(emc::ZQ_CAL, 1 << 30 | 1 << 1, latch + settle + calibration);
            } else {
                refresh(leave_power_down);
                let wait = settle + latch_wait.saturating_sub(latch_time);
                queue(emc::ZQ_CAL, calibrated_ranks | 1 << 1, wait);
            }
        }
        // The controller needs some time to latch the calibration.
        queue(emc::INTSTATUS, 0, 10);

        let reset_strobes = || {
            if next.opt_do_sw_qrst != 0 {
                queue(emc::ISSUE_QRST, 1, 0);
                queue(emc::ISSUE_QRST, 0, 2);
            }
        };
        if is_training {
            reset_strobes();
            queue(emc::INTSTATUS, 0, 1_020_000 / next_period);
            queue(emc::TRAINING_CMD, training.command(), 0);

            // Return to the clock from before.
            queue(emc::SWITCH_BACK_CTRL, 1, 0);
            if !trains_command || trains_second_rank {
                queue(emc::MRW3, set_points.select ^ 0xC0, 0);
                queue(emc::INTSTATUS, 0, 1_000_000 / next_period);
            }
            queue(emc::PIN, idle_pins, 0);
            queue(emc::CFG_SYNC, 1, 0);
            if ramp_back.is_needed() {
                queue(emc::DBG, active(queue_debug | 1 << 30), 0);
                self.ramp_down(next, ramp_back);
            } else {
                let fbio = emc.read(emc::FBIO_CFG5);
                queue(emc::FBIO_CFG5, fbio & !(1 << 27), 12);
                queue(emc::DBG, active(queue_debug | 1 << 30), 0);
            }
            queue(emc::STALL_THEN_EXE_AFTER_CLKCHANGE, 1, 0);
            queue(emc::DBG, active(queue_debug & !(1 << 30)), 0);
            if changes_termination {
                self.change_termination(now, next, true, false);
            }
            if ramp_back.is_needed() {
                self.ramp_up(&now.burst, period, ramp_back);
                wait_for_ramp();
                queue(emc::DBG, queue_debug, 0);
            } else {
                wait_for_ramp();
                queue(emc::FBIO_CFG5, emc.read(emc::FBIO_CFG5), 0);
                queue(emc::DBG, queue_debug, 12);
            }
            queue(emc::PIN, now.idle_pins(pins) | all_ranks, 0);

            if trains_command {
                queue(emc::TR_CTRL_0, 0x2A, 200_000 / period);
                queue(emc::TR_CTRL_0, 0x20, 1_000_000 / period);
                queue(emc::MRW3, set_points.enable_command_training & !1, 0);
                queue(emc::INTSTATUS, 0, 1_000_000 / period);
                let mode = now.burst.pmacro_data_rx_term_mode;
                queue(emc::PMACRO_DATA_RX_TERM_MODE, mode, 0);
            }
            queue(emc::DBG, debug, 0);
            let calibration = 1 + 1_000_000_u32.div_ceil(period);
            queue(emc::ZQ_CAL, calibrated_ranks | 1 << 0, 0);
            queue(emc::ZQ_CAL, calibrated_ranks | 1 << 1, calibration);
            if has_two_ranks && shares_resistor && (!trains_command || trains_second_rank) {
                queue(emc::ZQ_CAL, 1 << 30 | 1 << 0, 0);
                queue(emc::ZQ_CAL, 1 << 30 | 1 << 1, calibration);
            }
            if !trains_command {
                let set_point = set_points.select & 0xF3FF_FFF7 | next.misc_cfg_2 & 8;
                queue(emc::MRW3, set_point ^ 0xC00_00C0, 0);
            }
            queue(emc::SELF_REF, 0, 0);
            queue(emc::REF, refresh_ranks, 0);
        }
        reset_strobes();

        // With this bit, there are no more calibrations after the training.
        let zcal_mask = if next.misc_cfg_2 & 2 != 0 { 0 } else { !0 };
        queue(emc::DBG, active(debug), 0);
        if is_training {
            queue(emc::ZCAL_INTERVAL, now.burst.zcal_interval & zcal_mask, 0);
        }
        if is_training || next.save_restore_clkstop_pd != 0 {
            queue(emc::CFG, next.burst.cfg & !(1 << 28), 0);
        }
        if is_training {
            queue(emc::SEL_DPD_CTRL, now.emc_sel_dpd_ctrl, 0);
        }
        queue(emc::DBG, debug, 0);
        queue(emc::CFG_PIPE_CLK, pipe_clock, 0);
        queue(emc::INTSTATUS, 0, next.pipe_clk_delay);

        if is_training {
            let source = clk_rst.read(clkrst::CLK_SOURCE_EMC);
            clk_rst.write(clkrst::CLK_SOURCE_EMC_SAFE, source);
            let rate_khz = now.rate_khz;
            self.set_dll_clock(now, Clock { rate_khz, source });
        }
        let dll = emc.read(emc::CFG_DIG_DLL) & 0xFFFF_FFE4 | 0x8;
        emc.write(emc::CFG_DIG_DLL, next.with_dll_mode(dll));
        emc.read(emc::CFG_DIG_DLL);
        hardware.mc().read(mc::EMEM_ADR_CFG);
        emc.read(emc::INTSTATUS);
        // This starts everything that is in the queue.
        clk_rst.write(clkrst::CLK_SOURCE_EMC, clock.source);
        clk_rst.read(clkrst::CLK_SOURCE_EMC);
        if !controller.wait_for(emc::INTSTATUS, 0x10, true) {
            // Upstream leaves everything as it is in this case.
            return;
        }

        if is_training {
            controller.read_shadow(|| controller.save_results(training, next.results()));
        } else {
            if next.rate_khz > now.rate_khz {
                controller.write_mc(next.latency_allowance.iter());
                controller.update_timing();
            }
            self.directly(debug, |emc| {
                emc.write(emc::ZCAL_WAIT_CNT, next.burst.zcal_wait_cnt);
                emc.write(emc::ZCAL_INTERVAL, next.burst.zcal_interval & zcal_mask);
            });
        }
        let current = if is_training { &*now } else { &*next };
        if current.pllm_misc1_0_pllm_clamp_ph90 == 0 {
            clk_rst.set_bits(clkrst::PLLM_MISC1, PLLM_CLAMP);
        }

        self.directly(debug, |emc| emc.write(emc::CFG, next.burst.cfg));
        emc.write(emc::FDPD_CTRL_CMD_NO_RAMP, no_ramp);
        emc.write(emc::SEL_DPD_CTRL, next.emc_sel_dpd_ctrl);
        if is_training {
            self.directly(debug, |emc| {
                emc.write(emc::CFG, next.burst.cfg);
                emc.write(emc::SEL_DPD_CTRL, next.emc_sel_dpd_ctrl);
                emc.write(emc::ZCAL_WAIT_CNT, now.burst.zcal_wait_cnt);
                emc.write(emc::ZCAL_INTERVAL, next.burst.zcal_interval & zcal_mask);
                controller.write_auto_cal_configs(&next.emc_auto_cal_configs);
            });
            emc.write(emc::TR_DVFS, next.burst.tr_dvfs & !1);
        }
        self.directly(debug, |emc| {
            let common = next.burst.pmacro_autocal_cfg_common;
            emc.write(emc::PMACRO_AUTOCAL_CFG_COMMON, common);
        });
        controller.fix_power();

        self.directly(debug_shadow, |emc| {
            if clamps_pads {
                let pads = emc.read(emc::XM2COMPPADCTRL);
                for mask in [0x1CFF_FFFF, 0x0CFF_FFFF, 0x04FF_FFFF] {
                    emc.write(emc::XM2COMPPADCTRL, pads & mask);
                    hardware.wait_us(1);
                }
            }
            emc.set_bits(emc::PMACRO_DLL_CFG_1, DLL_CLOCK_SELECT);
            emc.read(emc::PMACRO_DLL_CFG_1);
            hardware.wait_us(2);
            clk_rst.set_bits(clkrst::CLK_SOURCE_EMC_DLL, 0xC00);
            clk_rst.read(clkrst::CLK_SOURCE_EMC_DLL);
        });
        emc.read(emc::DBG);

        if is_training {
            // The memory is back at the set point from before.
            self.state.use_second_set_point = !self.state.use_second_set_point;
        } else {
            if next.burst.cfg_dig_dll & 1 != 0 {
                let dll = emc.read(emc::CFG_DIG_DLL) & 0xFFFF_FFE4 | 0x9;
                emc.write(emc::CFG_DIG_DLL, next.with_dll_mode(dll));
                controller.update_timing();
            }
            emc.write(emc::AUTO_CAL_CONFIG, next.emc_auto_cal_config);
        }
        if now.periodic_training != 0 {
            now.current_clock_tree = now.trained_clock_tree;
        }
        self.stop_unused_pll(clock);
    }

    /// Makes the shadow registers the same as the ones in use after a training.
    #[doc(alias = "CleanupActiveShadowCopy")]
    fn clean_shadow_registers(&self, now: &Timing, next: &Timing) {
        const LOCKED: u32 = 1 << 2;

        let controller = &self.controller;
        let emc = controller.emc();
        let debug = emc.read(emc::DBG);
        emc.write(emc::DBG, debug & 0xF3FF_FFFF | 1 << 27);
        controller.update_timing();
        emc.clear_bits(emc::DBG, 0xC00_0000);
        let config = self.dll_config(now.burst.pmacro_dll_cfg_1);
        emc.write(emc::PMACRO_DLL_CFG_1, config);

        let dll = emc.read(emc::CFG_DIG_DLL) & !1;
        emc.write(emc::CFG_DIG_DLL, next.with_dll_mode(dll));
        controller.update_timing();
        let dll = emc.read(emc::CFG_DIG_DLL) & !1 | now.burst.cfg_dig_dll & 1;
        emc.write(emc::CFG_DIG_DLL, next.with_dll_mode(dll));
        controller.update_timing();
        controller.wait_for(emc::DIG_DLL_STATUS, LOCKED, true);
        controller.update_timing();

        let auto_cal = emc.read(emc::AUTO_CAL_CONFIG);
        let auto_cal = if next.misc_cfg_2 & 4 != 0 {
            auto_cal & 0xDFFF_F9FF
        } else {
            auto_cal & 0x5FFF_F9FF | 1 << 31
        };
        emc.write(emc::AUTO_CAL_CONFIG, auto_cal | 1 << 29);
    }
}

/// Returns the output delays with the drift of the clock tree in them.
#[doc(alias = "ApplyPeriodicCompensationTrimmer")]
fn compensate(timing: &mut Timing) -> (Trims, ChannelTrims) {
    /// The number of steps in a clock.
    const STEPS: u32 = 64;

    let (mut trims, mut trim_channels) = (timing.trims, timing.trim_channels);
    for (rank, clocks) in trim_channels.data.iter_mut().enumerate() {
        let drift = timing.delays().drift(rank);
        let mut new_clocks = [0; 2];
        for (byte, lines) in trims.output_lines(rank).iter_mut().enumerate() {
            let (channel, half) = (byte / 4, byte / 2 % 2);
            // Upstream compares without signs, so it takes all negative ones.
            let drift = match drift[channel][half] {
                drift if drift <= timing.tree_margin => 0,
                drift => drift,
            };
            let clock = (clocks[channel] >> (3 * byte)) & 7;
            let delays: [u32; 9] = core::array::from_fn(|line| {
                let steps = (lines[line / 4] >> (8 * (line % 4))) & 0xFF;
                (STEPS * clock + steps).wrapping_add(drift)
            });
            let clocks = delays
                .iter()
                .fold(8, |clocks, delay| clocks.min(delay / STEPS));
            *lines = [0; 3];
            for (line, delay) in delays.into_iter().enumerate() {
                let steps = delay.wrapping_sub(STEPS * clocks) & 0xFF;
                lines[line / 4] |= steps << (8 * (line % 4));
            }
            // Upstream mixes up the two bytes of a pair here.
            new_clocks[channel] |= (clocks & 7) << (3 * (byte ^ 1));
        }
        *clocks = new_clocks;
    }
    (trims, trim_channels)
}

impl Timing {
    /// Returns the value for `PIN` while the memory is powered down.
    fn idle_pins(&self, pins: u32) -> u32 {
        let pins = if self.misc_cfg_0 & 1 != 0 {
            pins & 0xFFFC_FFFF | (self.misc_cfg_0 >> 1 & 3) << 16
        } else {
            pins
        };
        pins & !7
    }

    /// Sets the mode in a value for `CFG_DIG_DLL`, unless it has to stay.
    fn with_dll_mode(&self, dll: u32) -> u32 {
        if self.misc_cfg_2 & 1 != 0 {
            dll
        } else {
            dll & !0xC0 | 0x80
        }
    }
}

/// The bit of `PMACRO_DLL_CFG_1` that selects the clock of the DLL.
const DLL_CLOCK_SELECT: u32 = 0x2000;

/// The bit of `PLLM_MISC1` that turns off the output that is a quarter late.
const PLLM_CLAMP: u32 = 1 << 31;

/// How the pads turn off and on, which is `misc_cfg_1` of a timing.
#[derive(Clone, Copy)]
struct Ramp(u32);

impl Ramp {
    fn is_needed(self) -> bool {
        self.0 & 3 != 2
    }

    /// Returns true if all steps are necessary even at a low speed.
    fn is_always_long(self) -> bool {
        self.0 & 3 == 3
    }

    fn step_ps(self) -> u32 {
        100_000 << (self.0 >> 2 & 7)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{Hardware, VARIANTS, Variant, fingerprint, fold};

    fn patch(timings: &mut [Timing; 2], variant: Variant) {
        for (index, timing) in (0..).zip(timings) {
            if variant.trains_everything() {
                if index > 0 {
                    timing.needs_training = Training(0x3FF);
                }
                timing.save_restore_mod_regs = Variant::CORRECTIONS;
            }
            if variant.flips_resistor() {
                timing.burst.zcal_wait_cnt ^= 1 << 31;
            }
            if variant.changes_options() {
                timing.misc_cfg_0 ^= 3 + 2 * index;
                timing.misc_cfg_1 = if variant.has_two_ranks() { 2 } else { 0x27 };
                timing.misc_cfg_2 ^= if variant.flips_resistor() { 0x1F } else { 0xC };
                timing.opt_do_sw_qrst ^= 1;
                timing.vtt_vdda_dual_channel ^= 1;
                timing.cya_allow_ref_cc ^= 1;
                timing.ref_b4_sref_en ^= 1;
                timing.save_restore_clkstop_pd ^= 1;
                timing.pllm_misc1_0_pllm_clamp_ph90 ^= index;
                timing.ramp_wait += index;
            }
        }
    }

    #[test]
    fn tables_are_the_ones_of_upstream() {
        let memories = [
            (3, 0x4435_127B_2F8F_A632),
            (7, 0x1503_09F1_681A_EA39),
            (8, 0x4EC8_E2BF_2E71_2842),
            (9, 0xD1BD_967F_0773_7FB8),
            (10, 0x9FD3_777E_496F_90AB),
            (11, 0x6D99_DDF5_95D4_7B5A),
            (16, 0xAF70_54AD_F588_AF38),
            (17, 0x5093_B4CE_9072_6B8C),
            (18, 0xF9F8_C042_395B_B897),
            (20, 0x99C4_D4BD_444F_9E6E),
            (25, 0xEF1C_29FF_20FA_29D7),
            (29, 0x99C4_D4BD_444F_9E6E),
            (32, 0xC7BC_FE8E_1319_4441),
        ];
        for (id, expected) in memories {
            let mut words = [0; WORDS];
            let changes = changes(DramId(id)).unwrap();
            tables::load(&mut words, &tables::mariko::BASE, changes);
            assert_eq!(fingerprint(words), expected, "DRAM id {id}");
        }
        for id in [0, 1, 2, 4, 35] {
            assert_eq!(changes(DramId(id)).err(), Some(Error::UnknownMemory(id)));
        }
    }

    /// The port takes this for granted instead of looking at the numbers.
    #[test]
    fn timings_have_the_same_shape() {
        for id in 0..DramId::COUNT as u32 {
            let Ok(changes) = changes(DramId(id)) else {
                continue;
            };
            let mut words = [0; WORDS];
            tables::load(&mut words, &tables::mariko::BASE, changes);
            let timings: &[Timing] = bytemuck::cast_slice(&words);
            let rates = timings.iter().map(|timing| timing.rate_khz);
            assert!(rates.eq([204_000, 1_600_000]));
            for timing in timings {
                assert_eq!(timing.counts, [228, 8, 138, 10, 33, 24, 4, 20, 5]);
                assert_eq!(timing.emc_fbio_cfg7 & 6, 6);
                assert_eq!(timing.trained, 0);
                assert!((timing.training_pattern as usize) < tables::PATTERNS.len());
            }
        }
    }

    /// The numbers come from a build of upstream's code for a computer. They
    /// cover all writes, all waits and the results of the training.
    #[test]
    fn does_what_upstream_does() {
        let memories = [
            (3, 0xFF92_F42F_A6A1_C313),
            (7, 0xB0B6_D5D9_D102_AF41),
            (8, 0x9F69_3444_747D_9C1C),
            (9, 0x6704_04F6_0F1B_0104),
            (10, 0xEDF6_01CC_0913_3BA2),
            (11, 0x8ECD_5B78_849C_A822),
            (16, 0x95F8_00E0_495F_44AB),
            (17, 0xE1FD_49B2_B972_7BC5),
            (18, 0x3334_19E4_216B_FFDF),
            (20, 0xA035_F493_6122_18C0),
            (25, 0xDCCF_60A9_503D_2F28),
            (29, 0xA035_F493_6122_18C0),
            (32, 0x02FD_BED6_0D98_1847),
        ];
        for (id, expected) in memories {
            let hashes = VARIANTS.map(|variant| {
                let mut training = MemoryTraining::new();
                let changes = changes(DramId(id)).unwrap();
                tables::load(&mut training.words, &tables::mariko::BASE, changes);
                patch(speeds(&mut training.words), variant);
                let hardware = Hardware::new(variant, 0x4018_8002);
                assert_eq!(training.train(&hardware), Ok(true));
                hardware.bus.mark("restore");
                training.restore_clock_rate(&hardware).unwrap();
                [hardware.fingerprint(), fingerprint(training.words)]
            });
            assert_eq!(fold(hashes), expected, "DRAM id {id}");
        }
    }
}
