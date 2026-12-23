// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The training for Erista.

mod timing;

use ams_exo_soc::fuse::{DramId, SocType};
use ams_reg::Registers;
use ams_tegra::Switch;
use ams_tegra::clkrst::{self, ClkSourceEmc2xClkSrc, Device, PllLock};
use ams_tegra::emc::{self, DbgWriteMux};

use crate::clock_tree::taps;
use crate::controller::{Clock, Controller, SetPoints};
use crate::registers::{ChannelTrims, Trims};
use crate::tables::{self, Change};
use crate::training::Training;
use crate::{Error, TrainingHardware};
use timing::{Burst, Timing};

const WORDS: usize = 3 * size_of::<Timing>() / size_of::<u32>();

/// The time that the memory needs to finish a calibration, in picoseconds.
const CALIBRATION_PS: u32 = 1_000_000;

/// Up to this clock period, the calibration starts before the clock changes.
const EARLY_CALIBRATION_PERIOD: u32 = 2400;

/// The timings and what the training found out about them.
#[doc(alias = "g_mtc_tables_buffer")]
#[derive(Debug)]
pub struct MemoryTraining {
    words: [u32; WORDS],
}

impl MemoryTraining {
    pub const fn new() -> Self {
        Self { words: [0; WORDS] }
    }

    /// Trains the memory and lets it run at 1600 MHz. Returns false without a
    /// change if that has happened before.
    #[doc(alias = "DoMemoryTrainingErista")]
    pub fn run(
        &mut self,
        hardware: &impl TrainingHardware,
        dram_id: DramId,
    ) -> Result<bool, Error> {
        tables::load(&mut self.words, &tables::erista::BASE, changes(dram_id)?);
        train(hardware, bytemuck::cast_slice_mut(&mut self.words))
    }
}

impl Default for MemoryTraining {
    fn default() -> Self {
        Self::new()
    }
}

#[doc(alias = "GetEmcDvfsTimingTables")]
fn changes(dram_id: DramId) -> Result<&'static [Change], Error> {
    match dram_id {
        DramId::ICOSA_SAMSUNG_4GB | DramId::ICOSA_MICRON_4GB | DramId::ICOSA_SAMSUNG_6GB => Ok(&[]),
        DramId::ICOSA_HYNIX_4GB => Ok(tables::erista::H4GB01),
        DramId(id) => Err(Error::UnknownMemory(id)),
    }
}

fn train(hardware: &impl TrainingHardware, timings: &mut [Timing]) -> Result<bool, Error> {
    let [at_204, at_800, at_1600] = timings else {
        unreachable!("there are three timings");
    };
    // The clock is only different if the training was done before.
    if hardware.clk_rst().read(clkrst::CLK_SOURCE_EMC) != at_204.clk_src_emc {
        return Ok(false);
    }

    let mut trainer = Trainer {
        controller: Controller::new(hardware, SocType::Erista)?,
        use_pllmb: false,
        has_pattern: false,
        use_second_set_point: false,
    };
    trainer.train(at_204, at_800)?;
    trainer.train(at_204, at_1600)?;
    trainer.change_speed(at_204, at_800)?;
    trainer.change_speed(at_800, at_1600)?;
    hardware.wait_us(100_000);
    trainer.follow_drift(at_1600);
    Ok(true)
}

struct Trainer<'a, H> {
    controller: Controller<'a, H>,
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

impl<H: TrainingHardware> Trainer<'_, H> {
    /// Finds the delays for `next` and returns to the clock of `now`.
    #[doc(alias = "TrainFreq")]
    fn train(&mut self, now: &Timing, next: &mut Timing) -> Result<(), Error> {
        let clock = self.prepare_clock(now, next)?;
        if !self.has_pattern {
            self.controller.write_pattern(next.training_pattern);
            self.has_pattern = true;
        }
        if next.trained == 0 {
            for training in next.needs_training.runs(self.controller.ranks) {
                self.change_clock(now, next, training, clock);
                self.clean_shadow_registers(now, next);
            }
            if next.needs_training != Training::NONE {
                next.trained = 1;
            }
        }
        if self.needs_pll_change(now, next)? {
            self.use_pllmb = !self.use_pllmb;
        }
        Ok(())
    }

    #[doc(alias = "Dvfs")]
    fn change_speed(&mut self, now: &Timing, next: &mut Timing) -> Result<(), Error> {
        let clock = self.prepare_clock(now, next)?;
        self.change_clock(now, next, Training::NONE, clock);
        self.follow_drift(next);
        Ok(())
    }

    #[doc(alias = "PllReprogram")]
    fn needs_pll_change(&self, now: &Timing, next: &Timing) -> Result<bool, Error> {
        use ClkSourceEmc2xClkSrc::{PllmOut0, PllmUd, PllmbOut0, PllmbUd};

        let clk_rst = self.controller.hardware.clk_rst();
        let divider = match self.controller.clock_source() {
            PllmUd | PllmOut0 => clk_rst.get(clkrst::PLLM_BASE, clkrst::PLLM_BASE_PLLM_DIVP),
            PllmbUd | PllmbOut0 => clk_rst.get(clkrst::PLLMB_BASE, clkrst::PLLMB_BASE_PLLMB_DIVP),
            _ => 0,
        };
        if divider > 5 {
            return Err(Error::InvalidPllDivider(divider));
        }
        Ok(now.clock().needs_pll_change(next.clock()))
    }

    /// Starts a PLL for the clock of `next` if necessary. Returns the value for
    /// `CLK_SOURCE_EMC`.
    fn prepare_clock(&mut self, now: &Timing, next: &Timing) -> Result<Clock, Error> {
        use ClkSourceEmc2xClkSrc::{PllmOut0, PllmUd, PllmbOut0, PllmbUd};

        let source = self.controller.clock_source();
        self.use_pllmb = matches!(source, PllmbUd | PllmbOut0);
        let needs_pll_change = self.needs_pll_change(now, next)?;
        if needs_pll_change {
            // The running PLL has to stay as it is, so take the other one.
            self.use_pllmb = matches!(source, PllmUd | PllmOut0);
            self.start_pll(next.rate_khz);
        }
        Ok(next.clock().with_pll(self.use_pllmb))
    }

    #[doc(alias = "ProgramPllm")]
    fn start_pll(&self, rate_khz: u32) {
        let clk_rst = self.controller.hardware.clk_rst();
        let divider = if rate_khz == 1_600_000 { 0 } else { 1 };
        if self.use_pllmb {
            let dividers = clkrst::PLLMB_BASE_PLLMB_DIVM.value(3)
                | clkrst::PLLMB_BASE_PLLMB_DIVN.value(0x7D)
                | clkrst::PLLMB_BASE_PLLMB_DIVP.value(divider);
            clk_rst.write_fields(clkrst::PLLMB_BASE, dividers);
            clk_rst.read(clkrst::PLLMB_BASE);
            let enable = clkrst::PLLMB_BASE_PLLMB_ENABLE.value(Switch::Enable);
            clk_rst.modify(clkrst::PLLMB_BASE, enable);
            let locked = clkrst::PLLMB_BASE_PLLMB_LOCK.value(PllLock::Lock);
            while !clk_rst.has(clkrst::PLLMB_BASE, locked) {}
        } else {
            let dividers = clkrst::PLLM_BASE_PLLM_DIVM.value(3)
                | clkrst::PLLM_BASE_PLLM_DIVN.value(0x7D)
                | clkrst::PLLM_BASE_PLLM_DIVP.value(divider);
            clk_rst.write_fields(clkrst::PLLM_BASE, dividers);
            clk_rst.read(clkrst::PLLM_BASE);
            let detect_lock = clkrst::PLLM_MISC2_PLLM_EN_LCKDET.value(Switch::Enable);
            clk_rst.modify(clkrst::PLLM_MISC2, detect_lock);
            let enable = clkrst::PLLM_BASE_PLLM_ENABLE.value(Switch::Enable);
            clk_rst.modify(clkrst::PLLM_BASE, enable);
            let locked = clkrst::PLLM_BASE_PLLM_LOCK.value(PllLock::Lock);
            while !clk_rst.has(clkrst::PLLM_BASE, locked) {}
        }
    }

    /// Runs `write` while writes go straight to the registers in use.
    #[doc(alias = "SetShadowBypass")]
    fn directly(&self, write: impl FnOnce(&H::Emc)) {
        let emc = self.controller.emc();
        let mux = emc::DBG_WRITE_MUX;
        emc.modify(emc::DBG, mux.value(DbgWriteMux::Active));
        write(emc);
        emc.modify(emc::DBG, mux.value(DbgWriteMux::Assembly));
    }

    #[doc(alias = "ChangeDllSrc")]
    fn set_dll_clock(&self, timing: &Timing, clock: Clock) {
        let clk_rst = self.controller.hardware.clk_rst();
        let source = clock.dll_source(timing.dll_clk_src);
        clk_rst.write(clkrst::CLK_SOURCE_EMC_DLL, source);
        clk_rst.read(clkrst::CLK_OUT_ENB_X);
        self.controller.hardware.wait_us(2);

        let register = if timing.clk_out_enb_x_0_clk_enb_emc_dll != 0 {
            clkrst::CLK_ENB_X_SET
        } else {
            clkrst::CLK_ENB_X_CLR
        };
        clk_rst.write_fields(register, Device::EMC_DLL.value(Switch::Enable));
        clk_rst.read(clkrst::CLK_OUT_ENB_X);
        self.controller.hardware.wait_us(2);
    }

    /// Locks the DLL to the next clock.
    #[doc(alias = "DllPrelock")]
    fn lock_dll(&self, next: &Timing, is_training: bool, clock: Clock) {
        const LOCKED_AND_UPDATED: u32 = 0x2_8000;

        let controller = &self.controller;
        let emc = controller.emc();
        let config = controller.hardware.emc_channel(1).read(emc::CFG_DIG_DLL);
        emc.write(emc::CFG_DIG_DLL, config & 0xFFFF_F824 | 0x3C8);
        controller.update_timing();
        controller.wait_for(emc::CFG_DIG_DLL, 1, false);

        emc.write(emc::DLL_CFG_0, next.burst.dll_cfg_0);
        emc.write(emc::DLL_CFG_1, next.burst.dll_cfg_1);
        self.set_dll_clock(next, clock);
        emc.set_bits(emc::CFG_DIG_DLL, 1);
        controller.update_timing();
        controller.wait_for(emc::CFG_DIG_DLL, 1, true);
        while !emc.read(emc::DIG_DLL_STATUS) & LOCKED_AND_UPDATED != 0 {}

        if is_training {
            self.directly(|emc| emc.clear_bits(emc::CFG_DIG_DLL, 1));
            controller.wait_for(emc::CFG_DIG_DLL, 1, false);
        }
    }

    /// Queues the steps that turn the pads off. Returns the time for them in
    /// picoseconds.
    #[doc(alias = "DvfsPowerRampDown")]
    fn ramp_down(&self, now: &Burst, next: Option<&Burst>, period: u32) -> u32 {
        let queue = |register, value, wait| self.controller.queue(register, value, wait);
        let steps = 100_000 / period + 1;
        let mut command_pads = now.pmacro_cmd_pad_tx_ctrl | 1 << 26;
        let mut data_pads = now.pmacro_data_pad_tx_ctrl;
        if let Some(next) = next {
            data_pads |= next.pmacro_data_pad_tx_ctrl & 0x101;
        }
        let bricks = now.pmacro_brick_ctrl_rfu1;
        let common_pads = now.pmacro_common_pad_tx_ctrl;

        queue(emc::PMACRO_CMD_PAD_TX_CTRL, command_pads, 0);
        queue(emc::FBIO_CFG5, now.fbio_cfg5 | 1 << 8, 12);
        let mut time = period * 12;
        if period < 1_000_000 / 1000 {
            let is_fast = period < 1_000_000 / 2400;
            if is_fast {
                command_pads = command_pads & !(1 << 1 | 1 << 24) | 1 << 9 | 1 << 16;
                queue(emc::PMACRO_CMD_PAD_TX_CTRL, command_pads, steps);
                data_pads = data_pads & !(1 << 1 | 1 << 24) | 1 << 9 | 1 << 16;
                queue(emc::PMACRO_DATA_PAD_TX_CTRL, data_pads, 0);
            }
            let wait = if is_fast { 0 } else { steps };
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks & !0x0112_0112, wait);
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks & !0x01BF_01BF, steps);
            if is_fast {
                command_pads &= !(1 << 1 | 1 << 24 | 1 << 9 | 1 << 16);
                queue(emc::PMACRO_CMD_PAD_TX_CTRL, command_pads, steps);
                data_pads &= !(1 << 1 | 1 << 24 | 1 << 9 | 1 << 16);
                queue(emc::PMACRO_DATA_PAD_TX_CTRL, data_pads, 0);
            }
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks & !0x07FF_07FF, wait);
            time += 300_000;
        } else {
            queue(
                emc::PMACRO_BRICK_CTRL_RFU1,
                bricks & !0x07FF_07FF,
                steps + 19,
            );
            time += 100_000 + 20 * period;
        }

        if period < 1_000_000 / 600 {
            queue(emc::PMACRO_COMMON_PAD_TX_CTRL, common_pads & !0x5, steps);
            queue(emc::PMACRO_COMMON_PAD_TX_CTRL, common_pads & !0xF, steps);
            queue(emc::INTSTATUS, 0, steps);
            time += 400_000;
        } else {
            queue(emc::PMACRO_COMMON_PAD_TX_CTRL, common_pads & !0xF, steps);
        }
        time
    }

    /// Queues the steps that turn the pads on again. Returns the time for them
    /// in picoseconds.
    #[doc(alias = "DvfsPowerRampUp")]
    fn ramp_up(&self, next: &Burst, period: u32) -> u32 {
        let queue = |register, value, wait| self.controller.queue(register, value, wait);
        let steps = 100_000 / period + 1;
        let mut command_pads = next.pmacro_cmd_pad_tx_ctrl | 1 << 26;
        let mut data_pads = next.pmacro_data_pad_tx_ctrl;
        let bricks = next.pmacro_brick_ctrl_rfu1;
        let common_pads = next.pmacro_common_pad_tx_ctrl;
        let fbio = next.fbio_cfg5 & !(1 << 8);

        let mut time = 0;
        if period < 1_000_000 / 600 {
            queue(emc::PMACRO_COMMON_PAD_TX_CTRL, common_pads & 0xA, 0);
            queue(emc::PMACRO_COMMON_PAD_TX_CTRL, common_pads & 0xF, steps);
            time += 100_000;
        } else {
            queue(emc::PMACRO_COMMON_PAD_TX_CTRL, common_pads | 0x8, 0);
        }

        if period < 1_000_000 / 1000 {
            let is_fast = period < 1_000_000 / 2400;
            if is_fast {
                command_pads = (command_pads | 1 << 9 | 1 << 16) & !(1 << 1 | 1 << 24);
                queue(emc::PMACRO_CMD_PAD_TX_CTRL, command_pads, steps);
                data_pads = (data_pads | 1 << 9 | 1 << 16) & !(1 << 1 | 1 << 24);
                queue(emc::PMACRO_DATA_PAD_TX_CTRL, data_pads, 0);
            }
            let wait = if is_fast { 0 } else { steps };
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks & 0xFE40_FE40, wait);
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks & 0xFEED_FEED, steps);
            if is_fast {
                command_pads |= 1 << 9 | 1 << 16 | 1 << 1 | 1 << 24;
                queue(emc::PMACRO_CMD_PAD_TX_CTRL, command_pads, steps);
                data_pads |= 1 << 9 | 1 << 16 | 1 << 1 | 1 << 24;
                queue(emc::PMACRO_DATA_PAD_TX_CTRL, data_pads, 0);
            }
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks, wait);
            queue(emc::FBIO_CFG5, fbio, 100_000 / period + 10);
            time += 400_000 + 10 * period;
        } else if period < 1_000_000 / 600 {
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks | 0x0600_0600, steps);
            queue(emc::FBIO_CFG5, fbio, 100_000 / period + 10);
            time += 100_000 + 10 * period;
        } else {
            queue(emc::PMACRO_BRICK_CTRL_RFU1, bricks | 0x0000_0600, 0);
            queue(emc::FBIO_CFG5, fbio, 12);
            time += 12 * period;
        }
        queue(emc::PMACRO_CMD_PAD_TX_CTRL, command_pads & !(1 << 26), 5);
        time
    }

    /// Lets the memory run with `next`. For a training it returns to the clock
    /// of `now` at the end, with the results in `next`.
    #[doc(alias = "FreqChange")]
    fn change_clock(&mut self, now: &Timing, next: &mut Timing, training: Training, clock: Clock) {
        let hardware = self.controller.hardware;
        let clk_rst = hardware.clk_rst();
        let controller = &self.controller;
        let emc = controller.emc();
        let queue = |register, value, wait| controller.queue(register, value, wait);

        let is_training = training.has(
            Training::ANY_COMMAND
                .or(Training::QUSE)
                .or(Training::ANY_DATA),
        );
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
        self.use_second_set_point = !self.use_second_set_point;

        let debug = emc.read(emc::DBG);
        let pins = emc.read(emc::PIN);
        let pipe_clock = emc.read(emc::CFG_PIPE_CLK);
        let config = next.burst.cfg & 0x0FFF_FFFF;
        let sel_dpd_ctrl = next.emc_sel_dpd_ctrl & 0xFFFF_FEC3;

        controller.disable_dll();
        let auto_cal = next.emc_auto_cal_config & 0x7FFF_F9FF | 0x600;
        emc.write(emc::AUTO_CAL_CONFIG, auto_cal);
        self.directly(|emc| {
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
        let bias = now.burst.pmacro_bg_bias_ctrl_0;
        let next_bias = next.burst.pmacro_bg_bias_ctrl_0;
        let changes_regulator = (bias ^ next_bias) & (1 << 2 | 1 << 0) != 0;
        let enables_regulator = next_bias & 1 << 0 == 0;
        // Both regulators run while the clock changes.
        let bias_mask = if enables_regulator { 1 << 0 } else { 1 << 2 };
        self.directly(|emc| {
            emc.write(emc::CFG, config);
            emc.write(emc::SEL_DPD_CTRL, sel_dpd_ctrl);
            emc.write(emc::CFG_PIPE_CLK, pipe_clock | 1);
            let no_ramp = next.emc_fdpd_ctrl_cmd_no_ramp;
            emc.write(emc::FDPD_CTRL_CMD_NO_RAMP, no_ramp & !1);
            if changes_regulator {
                emc.write(emc::PMACRO_BG_BIAS_CTRL_0, bias & !bias_mask);
            }

            // Turn on the generators of the reference voltage that are off.
            const GENERATORS: u32 = 1 << 0 | 1 << 8;
            let pads = now.burst.pmacro_data_pad_tx_ctrl;
            let next_pads = next.burst.pmacro_data_pad_tx_ctrl;
            if next_pads & !pads & GENERATORS != 0 {
                let pads = pads & !GENERATORS | next_pads & GENERATORS;
                emc.write(emc::PMACRO_DATA_PAD_TX_CTRL, pads);
                hardware.wait_us(1);
            } else if changes_regulator {
                hardware.wait_us(1);
            }
        });

        if next.burst.cfg_dig_dll & 1 != 0 {
            self.lock_dll(next, is_training, clock);
        } else {
            self.set_dll_clock(next, clock);
            controller.disable_dll();
        }

        self.directly(|_| controller.write_auto_cal_configs(&next.emc_auto_cal_configs));
        let auto_cal = auto_cal | 1 | next.emc_auto_cal_config & 1 << 29;
        emc.write(emc::AUTO_CAL_CONFIG, auto_cal);
        emc.write(emc::CFG_2, next.emc_cfg_2);

        let zcal_interval = now.burst.zcal_interval & 0xFF00_0000;
        let zcal_wait_count = next.burst.zcal_wait_cnt & !0x7FF;
        if trains_command && has_two_ranks {
            emc.write(emc::PIN, 0x107);
        }
        self.stretch_precharge(now);

        let set_points = SetPoints::new(
            next.emc_mrw3,
            self.use_second_set_point,
            controller.ranks,
            training,
        );
        emc.write(emc::MRW3, set_points.write);
        emc.write(emc::MRW, next.emc_mrw);
        emc.write(emc::MRW2, next.emc_mrw2);

        for (register, value) in next.settings(training).iter() {
            let value = match register {
                emc::CFG => value & 0x0FFF_FFFF,
                emc::ZCAL_INTERVAL => 0,
                emc::PMACRO_AUTOCAL_CFG_COMMON => value | 1 << 16,
                emc::PMACRO_DATA_PAD_TX_CTRL => value & 0xFEFE_FDFD,
                emc::PMACRO_CMD_PAD_TX_CTRL => value & 0xFAFE_FDFD | 1 << 26,
                emc::PMACRO_BRICK_CTRL_RFU1 => value & 0xF800_F800,
                emc::PMACRO_COMMON_PAD_TX_CTRL => value & 0xFFFF_FFF0,
                emc::TRAINING_CTRL if trains_second_rank => value | 1 << 14,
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
        for (register, value) in trims.iter() {
            emc.write(register, value);
        }
        controller.write_channels(&trim_channels);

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

        emc.write(emc::ZCAL_INTERVAL, zcal_interval);
        emc.write(emc::ZCAL_WAIT_CNT, zcal_wait_count);
        emc.write(emc::DBG, debug | 1 << 30 | 1 << 1);
        emc.write(emc::ZCAL_INTERVAL, zcal_interval);
        emc.write(emc::DBG, debug);

        let mut queue_debug = debug;
        if is_training {
            self.directly(|emc| {
                let common = next.burst.pmacro_autocal_cfg_common;
                emc.write(emc::PMACRO_AUTOCAL_CFG_COMMON, common | 1 << 16);
                if trains_command {
                    emc.write(emc::FBIO_CFG5, now.burst.fbio_cfg5 | 1 << 27);
                }
            });
            queue(emc::CFG_SYNC, 0, 0);
            queue_debug = debug & 0xF3FF_FFFF | 1 << 26;
            queue(emc::DBG, queue_debug, 0);
            queue_debug |= 1 << 30;
        }

        queue(emc::SELF_REF, 0x101, 0);
        if !trains_command && period <= EARLY_CALIBRATION_PERIOD {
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
            queue(emc::TR_CTRL_0, 0x15A, 0);
            queue(emc::INTSTATUS, 0, 1_000_000 / period);
        } else {
            queue(emc::MRW3, set_points.select | 8, precharge);
            queue(emc::INTSTATUS, 0, 1000 * next.dram.t_fc_lpddr4 / period);
        }
        queue(emc::PIN, pins & !7, 30);

        queue(emc::CFG_SYNC, 0, 0);
        queue(emc::DBG, queue_debug | 1 << 30 | 1 << 1, 0);
        let ramp_down_time = self.ramp_down(&now.burst, Some(&next.burst), period);
        queue(emc::STALL_THEN_EXE_AFTER_CLKCHANGE, 1, 0);
        if !is_training {
            queue(emc::DBG, queue_debug & !(1 << 30) | 1 << 1, 0);
        }
        let ramp_up_time = self.ramp_up(next.settings(training), next_period);
        queue(emc::DBG, queue_debug, 0);

        let all_ranks = if has_two_ranks { 7 } else { 1 };
        let ranks = match (trains_command, has_two_ranks, trains_second_rank) {
            (false, _, _) => all_ranks,
            (true, false, _) => 0,
            (true, true, false) => 6,
            (true, true, true) => 5,
        };
        queue(emc::PIN, pins & !7 | ranks, 0);

        let leave_power_down = (1000 * next.dram.t_pdex).div_ceil(next_period);
        if !trains_command {
            let is_early = period <= EARLY_CALIBRATION_PERIOD;
            let latch_wait = if is_early {
                let calibration = (CALIBRATION_PS - 1000 * next.dram.t_fc_lpddr4) / next_period;
                calibration.saturating_sub((ramp_up_time + ramp_down_time) / next_period)
            } else {
                (CALIBRATION_PS / next_period).saturating_sub(leave_power_down)
            };
            let refresh = |wait| {
                if !is_training {
                    let set_point = set_points.select & 0xF3FF_FFF7 | 0xC00_0000;
                    queue(emc::MRW3, set_point, wait);
                    queue(emc::SELF_REF, 0x100, 0);
                    queue(emc::REF, 0, 0);
                }
            };
            if !is_early {
                queue(emc::ZQ_CAL, calibrated_ranks | 1 << 0, leave_power_down);
            }
            if has_two_ranks && shares_resistor {
                let wait = latch_wait + leave_power_down;
                queue(emc::ZQ_CAL, 2 << 30 | 1 << 1, wait);
                queue(emc::ZQ_CAL, 1 << 30 | 1 << 1, 0);
                refresh(0);
                let wait = CALIBRATION_PS / next_period;
                queue(emc::ZQ_CAL, 1 << 30 | 1 << 1, wait);
            } else {
                refresh(leave_power_down);
                queue(emc::ZQ_CAL, calibrated_ranks | 1 << 1, latch_wait);
            }
        }
        // The controller needs some time to latch the calibration.
        queue(emc::INTSTATUS, 0, 10);

        if is_training {
            queue(emc::INTSTATUS, 0, 1_020_000 / next_period);
            queue(emc::TRAINING_CMD, training.command(), 0);
            if changes_regulator {
                queue(emc::PMACRO_BG_BIAS_CTRL_0, bias & !bias_mask, 0);
            }

            // Return to the clock from before.
            queue(emc::SWITCH_BACK_CTRL, 1, 0);
            if !trains_command || trains_second_rank {
                queue(emc::MRW3, set_points.select ^ 0xC0, 0);
                queue(emc::INTSTATUS, 0, 1_000_000 / next_period);
            }
            queue(emc::PIN, pins & !7, 0);
            queue(emc::CFG_SYNC, 0, 0);
            queue(emc::DBG, queue_debug | 1 << 30 | 1 << 1, 0);
            self.ramp_down(&next.burst, None, next_period);
            queue(emc::STALL_THEN_EXE_AFTER_CLKCHANGE, 1, 0);
            queue(emc::DBG, queue_debug & !(1 << 30) | 1 << 1, 0);
            self.ramp_up(&now.burst, period);
            queue(emc::DBG, queue_debug, 0);
            queue(emc::PIN, pins & !7 | all_ranks, 0);

            let calibration = CALIBRATION_PS / period;
            if trains_command {
                queue(emc::TR_CTRL_0, 0x4A, 200_000 / period);
                queue(emc::TR_CTRL_0, 0x40, 1_000_000 / period);
                queue(emc::MRW3, set_points.enable_command_training & !1, 0);
                queue(emc::INTSTATUS, 0, 1_000_000 / period);
                let mode = now.burst.pmacro_data_rx_term_mode;
                queue(emc::PMACRO_DATA_RX_TERM_MODE, mode, 0);
            }
            queue(emc::DBG, debug, 0);
            queue(emc::ZQ_CAL, 2 << 30 | 1 << 0, 0);
            queue(emc::ZQ_CAL, 2 << 30 | 1 << 1, calibration);
            if has_two_ranks && (!trains_command || trains_second_rank) {
                queue(emc::ZQ_CAL, 1 << 30 | 1 << 0, 0);
                queue(emc::ZQ_CAL, 1 << 30 | 1 << 1, calibration);
            }
            if !trains_command {
                let set_point = (set_points.select ^ 0xC0) & 0xF3FF_FFF7 | 0xC00_0000;
                queue(emc::MRW3, set_point, 0);
            }
            queue(emc::SELF_REF, 0x100, 0);
        }

        if changes_regulator {
            self.directly(|_| {
                if is_training {
                    queue(emc::PMACRO_BG_BIAS_CTRL_0, bias, 1_250_000 / period);
                } else {
                    let wait = 1_250_000_u32.saturating_sub(ramp_up_time) / next_period;
                    queue(emc::PMACRO_BG_BIAS_CTRL_0, next_bias, wait);
                }
            });
        }
        if is_training {
            queue(emc::REF, 0, 0);
        }
        self.directly(|_| {
            if is_training {
                queue(emc::ZCAL_INTERVAL, now.burst.zcal_interval, 0);
            }
            queue(emc::CFG, next.burst.cfg & !(1 << 28), 0);
            if is_training {
                queue(emc::SEL_DPD_CTRL, now.emc_sel_dpd_ctrl, 0);
            }
        });
        queue(emc::CFG_PIPE_CLK, pipe_clock, 0);
        if changes_regulator {
            let mask = if enables_regulator { 1 << 2 } else { 1 << 0 };
            emc.write(emc::PMACRO_BG_BIAS_CTRL_0, next_bias & !mask);
        }

        if is_training {
            let source = clk_rst.read(clkrst::CLK_SOURCE_EMC);
            clk_rst.write(clkrst::CLK_SOURCE_EMC_SAFE, source);
            let rate_khz = now.rate_khz;
            self.set_dll_clock(now, Clock { rate_khz, source });
        }
        let dll = emc.read(emc::CFG_DIG_DLL) & 0xFFFF_FF24 | 0x88;
        emc.write(emc::CFG_DIG_DLL, dll);
        // This starts everything that is in the queue.
        clk_rst.write(clkrst::CLK_SOURCE_EMC, clock.source);
        controller.wait_for(emc::INTSTATUS, 0x10, true);

        if is_training {
            controller.read_shadow(|| {
                controller.save_results(training, next.results());
                self.save_quse(next, training);
            });
        } else if next.rate_khz > now.rate_khz {
            controller.write_mc(next.latency_allowance.iter());
            controller.update_timing();
        }

        self.directly(|emc| {
            emc.write(emc::ZCAL_WAIT_CNT, next.burst.zcal_wait_cnt);
            emc.write(emc::ZCAL_INTERVAL, next.burst.zcal_interval);
        });
        self.directly(|emc| emc.write(emc::CFG, next.burst.cfg));
        emc.write(emc::FDPD_CTRL_CMD_NO_RAMP, next.emc_fdpd_ctrl_cmd_no_ramp);
        emc.write(emc::SEL_DPD_CTRL, next.emc_sel_dpd_ctrl);
        if is_training {
            self.directly(|emc| {
                emc.write(emc::CFG, next.burst.cfg);
                emc.write(emc::SEL_DPD_CTRL, next.emc_sel_dpd_ctrl);
                emc.write(emc::ZCAL_WAIT_CNT, now.burst.zcal_wait_cnt);
                emc.write(emc::ZCAL_INTERVAL, now.burst.zcal_interval);
                controller.write_auto_cal_configs(&now.emc_auto_cal_configs);
            });
            emc.write(emc::TR_DVFS, next.burst.tr_dvfs & !1);
        }
        self.directly(|emc| {
            let common = next.burst.pmacro_autocal_cfg_common;
            emc.write(emc::PMACRO_AUTOCAL_CFG_COMMON, common);
        });
        controller.fix_power();

        if is_training {
            // The memory is back at the set point from before.
            self.use_second_set_point = !self.use_second_set_point;
            emc.write(emc::AUTO_CAL_CONFIG, now.emc_auto_cal_config);
        } else {
            if next.burst.cfg_dig_dll & 1 != 0 {
                let dll = emc.read(emc::CFG_DIG_DLL) & 0xFFFF_FF24 | 0x89;
                emc.write(emc::CFG_DIG_DLL, dll);
                controller.update_timing();
                controller.wait_for(emc::CFG_DIG_DLL, 1, true);
            }
            emc.write(emc::AUTO_CAL_CONFIG, next.emc_auto_cal_config);
        }
    }

    /// Gives the memory more time to finish writes and to close rows, which it
    /// needs before the clock changes.
    fn stretch_precharge(&self, now: &Timing) {
        const LIMIT: u32 = 63;

        let period = now.period();
        let read_to_precharge = match period {
            938.. => 8,
            750.. => 10,
            625.. => 12,
            535.. => 14,
            _ => 16,
        };
        let write_time = 7500_u32.div_ceil(period).max(8);
        let postamble = (now.emc_mrw & 0x80) >> 7;
        let needed = now.dram.rl
            + 3600_u32.div_ceil(period)
            + write_time
            + postamble
            + 1
            + read_to_precharge;
        let burst = &now.burst;
        if burst.rp >= needed {
            return;
        }

        let (mut rp, mut r2p, mut w2p, mut trpab) = (burst.rp, burst.r2p, burst.w2p, burst.trpab);
        if needed > r2p + rp {
            r2p = needed - rp;
            if r2p > LIMIT {
                rp = r2p + rp - LIMIT;
                trpab = trpab.max(rp);
                r2p = LIMIT;
            }
        }
        if rp < write_time {
            w2p = w2p + write_time - rp;
            if w2p > LIMIT {
                rp = rp + w2p - LIMIT;
                trpab = trpab.max(rp);
                w2p = LIMIT;
            }
        }
        if (rp, r2p, w2p, trpab) != (burst.rp, burst.r2p, burst.w2p, burst.trpab) {
            self.directly(|emc| {
                emc.write(emc::RP, rp);
                emc.write(emc::R2P, r2p);
                emc.write(emc::W2P, w2p);
                emc.write(emc::TRPAB, trpab);
            });
            self.controller.hardware.wait_us(1);
        }
    }

    /// Copies the results for QUSE from the registers.
    fn save_quse(&self, timing: &mut Timing, training: Training) {
        let controller = &self.controller;
        let channels = [0, 1].map(|channel| controller.hardware.emc_channel(channel));
        if training.has(Training::QUSE.or(Training::READ)) {
            for rank in 0..controller.ranks {
                timing.trim_channels.quse[rank] =
                    [0, 1].map(|channel| channels[channel].read(ChannelTrims::QUSE[rank][channel]));
                controller.save_pairs(Trims::QUSE, rank, &mut timing.trims.quse[rank]);
            }
        }
        if training.has(Training::QUSE_VREF) {
            timing.trims.strobe_vref = if controller.ranks == 2 {
                channels.map(|emc| {
                    let first = emc.read(emc::TRAINING_OPT_DQS_IB_VREF_RANK0);
                    let second = emc.read(emc::TRAINING_OPT_DQS_IB_VREF_RANK1);
                    average_bytes(first, second)
                })
            } else {
                [
                    controller.emc().read(emc::PMACRO_IB_VREF_DQS_0),
                    channels[1].read(emc::PMACRO_IB_VREF_DQS_1),
                ]
            };
        }
    }

    /// Makes the shadow registers the same as the ones in use after a training.
    #[doc(alias = "CleanupActiveShadowCopy")]
    fn clean_shadow_registers(&self, now: &Timing, next: &Timing) {
        let controller = &self.controller;
        let emc = controller.emc();
        let debug = emc.read(emc::DBG);
        emc.write(emc::DBG, debug & 0xF3FF_FFFF | 1 << 27);
        let update = emc.read(emc::CFG_UPDATE);
        emc.write(emc::CFG_UPDATE, update & !6 | 4);
        controller.update_timing();
        emc.clear_bits(emc::CFG_UPDATE, 6);
        emc.clear_bits(emc::DBG, 0xC00_0000);

        let dll = emc.read(emc::CFG_DIG_DLL);
        emc.write(emc::CFG_DIG_DLL, dll & 0xFFFF_FF3E | 0x80);
        controller.update_timing();
        let enable = u32::from(next.burst.cfg_dig_dll == 1);
        let dll = emc.read(emc::CFG_DIG_DLL);
        emc.write(emc::CFG_DIG_DLL, dll & 0xFFFF_FF3E | 0x80 | enable);
        controller.update_timing();
        while emc.read(emc::DIG_DLL_STATUS) & 1 << 15 == 0 {}

        emc.write(emc::RP, now.burst.rp);
        emc.write(emc::R2P, now.burst.r2p);
        emc.write(emc::W2P, now.burst.w2p);
        emc.write(emc::TRPAB, now.burst.trpab);
        controller.update_timing();
    }

    /// Changes the output delays if the clock tree has moved.
    #[doc(alias = "PeriodicCompensationRoutine")]
    fn follow_drift(&self, timing: &mut Timing) {
        const STATUS_BUSY: u32 = 1;

        if timing.periodic_training == 0 {
            return;
        }
        let controller = &self.controller;
        let emc = controller.emc();
        let config = emc.read(emc::CFG);
        let dll = emc.read(emc::CFG_DIG_DLL);
        let update = emc.read(emc::CFG_UPDATE);
        emc.write(emc::CFG_DIG_DLL, dll & !1);
        emc.write(emc::CFG_UPDATE, update & 0xFFFF_F9FF | 0x400);
        emc.write(emc::CFG, config & 0x0FFF_FFFF);
        controller.update_timing();
        controller.wait_for_awake_memory();
        controller.wait_for(emc::EMC_STATUS, STATUS_BUSY, false);

        let drift = controller.track_drift(timing.oscillators(), timing.delays());
        if taps(drift, timing.rate_khz) > timing.tree_margin {
            let (mut trims, trim_channels) = compensate(timing);
            for rank in 0..2 {
                for (pair, &value) in trims.output(rank).iter().enumerate() {
                    emc.write(Trims::pair_register(Trims::OUTPUT, rank, pair), value);
                }
            }
            for (register, values) in ChannelTrims::DATA.into_iter().zip(trim_channels.data) {
                emc.write(register, values[0]);
            }
        }
        emc.write(emc::CFG, config);
        emc.write(emc::CFG_DIG_DLL, dll);
        emc.write(emc::TIMING_CONTROL, 1);
        emc.write(emc::CFG_UPDATE, update);
    }
}

/// Returns the output delays with the drift of the clock tree in them.
#[doc(alias = "ApplyPeriodicCompensationTrimmer")]
fn compensate(timing: &mut Timing) -> (Trims, ChannelTrims) {
    /// The number of steps in a clock.
    const STEPS: i32 = 64;

    let (mut trims, mut trim_channels) = (timing.trims, timing.trim_channels);
    for (rank, clocks) in trim_channels.data.iter_mut().enumerate() {
        // Upstream wants to leave out small changes. It compares without signs
        // though, so it takes them all.
        let drift = timing.delays().drift(rank);
        let output = trims.output(rank);
        let mut new_clocks = 0;
        for byte in 0..8 {
            let (channel, half) = (byte / 4, byte / 2 % 2);
            let shift = 16 * (byte % 2);
            let clock = (clocks[channel] >> (3 * byte)) & 7;
            let delay = ((output[byte / 2] >> shift) & 0x3FF) + 64 * clock;
            let delay = delay.wrapping_add(drift[channel][half]).cast_signed();
            let steps = (delay % STEPS).cast_unsigned() & 0x3FF;
            output[byte / 2] = output[byte / 2] & !(0xFFFF << shift) | steps << shift;
            new_clocks |= ((delay / STEPS).cast_unsigned() & 7) << (3 * byte);
        }
        *clocks = [new_clocks; 2];
    }
    (trims, trim_channels)
}

fn average_bytes(first: u32, second: u32) -> u32 {
    let second = second.to_le_bytes();
    let mut bytes = first.to_le_bytes();
    for (byte, other) in bytes.iter_mut().zip(second) {
        *byte = byte.midpoint(other);
    }
    u32::from_le_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{Hardware, VARIANTS, Variant, fingerprint, fold};

    fn patch(timings: &mut [Timing], variant: Variant) {
        for (index, timing) in timings.iter_mut().enumerate() {
            if variant.trains_everything() {
                if index > 0 {
                    timing.needs_training = Training(0x3FF);
                }
                timing.save_restore_mod_regs = Variant::CORRECTIONS;
            }
            if variant.flips_resistor() {
                timing.burst.zcal_wait_cnt ^= 1 << 31;
            }
            if variant.changes_options() && index > 0 {
                let bit = if variant.has_two_ranks() { 1 } else { 4 };
                timing.burst.pmacro_bg_bias_ctrl_0 ^= bit;
                timing.averages.control ^= 1;
                timing.periodic_training = 1;
            }
        }
    }

    #[test]
    fn tables_are_the_ones_of_upstream() {
        let memories = [
            (DramId::ICOSA_SAMSUNG_4GB, 0x79A5_F327_8A08_0A44),
            (DramId::ICOSA_HYNIX_4GB, 0xC095_FD78_267F_588A),
            (DramId::ICOSA_MICRON_4GB, 0x79A5_F327_8A08_0A44),
            (DramId::ICOSA_SAMSUNG_6GB, 0x79A5_F327_8A08_0A44),
        ];
        for (dram_id, expected) in memories {
            let mut words = [0; WORDS];
            tables::load(&mut words, &tables::erista::BASE, changes(dram_id).unwrap());
            assert_eq!(fingerprint(words), expected, "{dram_id:?}");
        }
        let unknown = changes(DramId::IOWA_HYNIX_1Y_4GB);
        assert_eq!(unknown.err(), Some(Error::UnknownMemory(3)));
    }

    /// The port takes this for granted instead of looking at the numbers.
    #[test]
    fn timings_have_the_same_shape() {
        for id in 0..DramId::COUNT as u32 {
            let Ok(changes) = changes(DramId(id)) else {
                continue;
            };
            let mut words = [0; WORDS];
            tables::load(&mut words, &tables::erista::BASE, changes);
            let timings: &[Timing] = bytemuck::cast_slice(&words);
            let rates = timings.iter().map(|timing| timing.rate_khz);
            assert!(rates.eq([204_000, 800_000, 1_600_000]));
            for timing in timings {
                assert_eq!(timing.counts, [221, 8, 138, 10, 33, 24, 4, 20, 5]);
                assert_eq!(timing.burst.fbio_cfg7 & 6, 6);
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
            (DramId::ICOSA_SAMSUNG_4GB, 0xB2E5_26C6_4DDA_0FA0),
            (DramId::ICOSA_HYNIX_4GB, 0x7095_F82F_4076_401F),
            (DramId::ICOSA_MICRON_4GB, 0xB2E5_26C6_4DDA_0FA0),
            (DramId::ICOSA_SAMSUNG_6GB, 0xB2E5_26C6_4DDA_0FA0),
        ];
        for (dram_id, expected) in memories {
            let hashes = VARIANTS.map(|variant| {
                let mut words = [0; WORDS];
                tables::load(&mut words, &tables::erista::BASE, changes(dram_id).unwrap());
                patch(bytemuck::cast_slice_mut(&mut words), variant);
                let hardware = Hardware::new(variant, 0x4018_8002);
                let timings = bytemuck::cast_slice_mut(&mut words);
                assert_eq!(train(&hardware, timings), Ok(true));
                [hardware.fingerprint(), fingerprint(words)]
            });
            assert_eq!(fold(hashes), expected, "{dram_id:?}");
        }
    }
}
