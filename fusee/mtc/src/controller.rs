// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the training does in the same way on both SoCs.

use ams_exo_soc::fuse::SocType;
use ams_reg::{Register, Registers};
use ams_tegra::clkrst::{
    CLK_SOURCE_EMC, CLK_SOURCE_EMC_EMC_2X_CLK_DIVISOR, CLK_SOURCE_EMC_EMC_2X_CLK_SRC,
    ClkSourceEmc2xClkSrc,
};
use ams_tegra::emc::{self, DBG_WRITE_MUX, DbgWriteMux, Emc};
use ams_tegra::mc::{self, Mc};

use crate::clock_tree::{ClockTree, Delays, Oscillators};
use crate::registers::{ChannelBurst, ChannelTrims, ChannelValues, LineDelays, Trims};
use crate::tables::PATTERNS;
use crate::training::Training;
use crate::{Error, TrainingHardware};

const STATUS_POWERED_DOWN: [u32; 2] = [0x10, 0x30];
const STATUS_IN_SELF_REFRESH: u32 = 0x300;
const STATUS_MRR_DIVLD: u32 = 1 << 20;
const STATUS_TIMING_UPDATE_STALLED: u32 = 1 << 23;

/// The memory controller with both channels in use, as in all timings.
pub(crate) struct Controller<'a, H> {
    pub(crate) hardware: &'a H,
    pub(crate) soc_type: SocType,
    /// The number of ranks, which is 1 or 2.
    pub(crate) ranks: usize,
}

impl<'a, H: TrainingHardware> Controller<'a, H> {
    pub(crate) fn new(hardware: &'a H, soc_type: SocType) -> Result<Self, Error> {
        let memory_type = hardware.emc().get(emc::FBIO_CFG5, emc::FBIO_CFG5_DRAM_TYPE);
        if memory_type != emc::FbioCfg5DramType::Lpddr4 {
            return Err(Error::WrongMemoryType);
        }
        Ok(Self {
            hardware,
            soc_type,
            ranks: hardware.mc().read(mc::EMEM_ADR_CFG) as usize % 2 + 1,
        })
    }

    pub(crate) fn emc(&self) -> &'a H::Emc {
        self.hardware.emc()
    }

    /// Returns the registers to read from for a channel. Upstream reads the
    /// first channel through the shared registers on Erista.
    fn reader(&self, channel: usize) -> &'a H::Emc {
        if channel == 0 && self.soc_type == SocType::Erista {
            self.emc()
        } else {
            self.hardware.emc_channel(channel)
        }
    }

    /// Waits until one of the bits is set or all are clear in both channels.
    /// Returns false if that takes too long.
    #[doc(alias = "WaitForUpdate")]
    pub(crate) fn wait_for(&self, register: Register<Emc>, mask: u32, set: bool) -> bool {
        const TIMEOUT_US: u32 = 1000;
        let arrived = [0, 1].map(|channel| {
            let emc = self.reader(channel);
            (0..TIMEOUT_US).any(|_| {
                let arrived = (emc.read(register) & mask != 0) == set;
                if !arrived {
                    self.hardware.wait_us(1);
                }
                arrived
            })
        });
        arrived == [true; 2]
    }

    /// Makes the settings in the shadow registers take effect.
    #[doc(alias = "TimingUpdate")]
    pub(crate) fn update_timing(&self) {
        self.emc().write(emc::TIMING_CONTROL, 1);
        self.wait_for(emc::EMC_STATUS, STATUS_TIMING_UPDATE_STALLED, false);
    }

    /// Returns where the clock of the memory comes from.
    pub(crate) fn clock_source(&self) -> ClkSourceEmc2xClkSrc {
        let clk_rst = self.hardware.clk_rst();
        clk_rst.get(CLK_SOURCE_EMC, CLK_SOURCE_EMC_EMC_2X_CLK_SRC)
    }

    /// Writes `AUTO_CAL_CONFIG2` and the registers after it.
    pub(crate) fn write_auto_cal_configs(&self, values: &[u32; 7]) {
        let registers = [
            emc::AUTO_CAL_CONFIG2,
            emc::AUTO_CAL_CONFIG3,
            emc::AUTO_CAL_CONFIG4,
            emc::AUTO_CAL_CONFIG5,
            emc::AUTO_CAL_CONFIG6,
            emc::AUTO_CAL_CONFIG7,
            emc::AUTO_CAL_CONFIG8,
        ];
        for (index, (register, &value)) in registers.into_iter().zip(values).enumerate() {
            // On Mariko, upstream writes the others to the first channel only.
            let emc = if index > 0 && self.soc_type == SocType::Mariko {
                self.hardware.emc_channel(0)
            } else {
                self.emc()
            };
            emc.write(register, value);
        }
    }

    /// Works around a fault that costs power after a change of the clock.
    pub(crate) fn fix_power(&self) {
        let emc = self.emc();
        emc.write(emc::PMACRO_CFG_PM_GLOBAL_0, 0xFF_0000);
        emc.write(emc::PMACRO_TRAINING_CTRL_0, 0x8);
        emc.write(emc::PMACRO_TRAINING_CTRL_1, 0x8);
        emc.write(emc::PMACRO_CFG_PM_GLOBAL_0, 0);
    }

    #[doc(alias = "DllDisable")]
    pub(crate) fn disable_dll(&self) {
        self.emc().clear_bits(emc::CFG_DIG_DLL, 1);
        self.update_timing();
        self.wait_for(emc::CFG_DIG_DLL, 1, false);
    }

    /// Queues a write for the moment when the clock changes, and lets `wait`
    /// clocks pass after the one before it.
    #[doc(alias = "CcfifoWrite")]
    pub(crate) fn queue(&self, register: Register<Emc>, value: u32, wait: u32) {
        self.emc().write(emc::CCFIFO_DATA, value);
        let address = register.offset() as u32 | (wait & 0x7FFF) << 16 | 1 << 31;
        self.emc().write(emc::CCFIFO_ADDR, address);
    }

    /// Queues the settings for the set of mode registers that comes next. The
    /// values are for `MRW6`, `MRW14`, `MRW7` and `MRW15`.
    pub(crate) fn queue_mode_registers(&self, set_point: u32, now: [u32; 4], next: [u32; 4]) {
        // These bits belong to the set that is in use now.
        const IN_USE: [u32; 4] = [0xC0C0, 0x3838, 0xC0C0, 0x3838];

        self.queue(emc::MRW3, set_point ^ 0x40, 0);
        let registers = [emc::MRW6, emc::MRW14, emc::MRW7, emc::MRW15];
        // The last two are for the second rank.
        for (index, register) in registers.into_iter().enumerate().take(2 * self.ranks) {
            let value = next[index] & !IN_USE[index] | now[index] & IN_USE[index];
            self.queue(register, value, 0);
        }
    }

    pub(crate) fn write_mc(&self, values: impl Iterator<Item = (Register<Mc>, u32)>) {
        for (register, value) in values {
            self.hardware.mc().write(register, value);
        }
    }

    pub(crate) fn wait_for_awake_memory(&self) {
        let powered_down = STATUS_POWERED_DOWN[self.ranks - 1];
        self.wait_for(emc::EMC_STATUS, powered_down, false);
        self.wait_for(emc::EMC_STATUS, STATUS_IN_SELF_REFRESH, false);
    }

    pub(crate) fn write_channels(&self, values: &impl ChannelValues) {
        values.for_each(|channel, register, value| {
            self.hardware.emc_channel(channel).write(register, value);
        });
    }

    /// Starts the oscillators in the memory and waits for them to finish.
    #[doc(alias = "StartPeriodicCompensation")]
    pub(crate) fn run_oscillators(&self, oscillators: Oscillators) {
        self.emc().write(emc::MPC, 0x4B);
        self.emc().read(emc::MPC);
        self.hardware.wait_us(oscillators.time_us());
    }

    /// Returns what the oscillators of a rank counted, for each channel and half
    /// of the lines.
    pub(crate) fn read_oscillators(&self, rank: usize) -> [[u32; 2]; 2] {
        let read = |mode_register: u32| {
            let select = if rank == 0 { 2 } else { 1 };
            let request = select << 30 | mode_register << 16;
            self.emc().write(emc::MRR, request);
            self.wait_for(emc::EMC_STATUS, STATUS_MRR_DIVLD, true);
            [0, 1].map(|channel| self.reader(channel).read(emc::MRR))
        };
        let high = read(19);
        let low = read(18);
        [0, 1].map(|channel| {
            [0, 8].map(|half| {
                let high = high[channel] >> half & 0xFF;
                let low = low[channel] >> half & 0xFF;
                if self.soc_type == SocType::Mariko && rank == 1 {
                    // Upstream mixes both parts up for this rank.
                    (high | low) << 8
                } else {
                    high << 8 | low
                }
            })
        })
    }

    fn sample(&self, oscillators: Oscillators, count: u32, delays: &mut Delays<'_>) {
        delays.averages.delays = ClockTree::default();
        for _ in 0..count {
            self.run_oscillators(oscillators);
            for rank in 0..self.ranks {
                let counts = self.read_oscillators(rank);
                delays.add(self.soc_type, oscillators, rank, counts);
            }
        }
        delays.divide(self.ranks, count);
    }

    /// Finds out how far the delays are from the ones after the training. If the
    /// timing before has averages, `known` has them. Returns the largest change.
    #[doc(alias = "PeriodicCompensationHandler")]
    pub(crate) fn measure_drift(
        &self,
        oscillators: Oscillators,
        known: Option<ClockTree>,
        mut delays: Delays<'_>,
    ) -> u32 {
        *delays.current = *delays.trained;
        match known {
            Some(known) if delays.averages.control & 1 != 0 => delays.averages.delays = known,
            _ => self.sample(oscillators, delays.averages.samples, &mut delays),
        }
        delays.settle(self.soc_type, self.ranks, false)
    }

    /// Measures the delays that belong to the training that comes next.
    #[doc(alias = "PeriodicCompensationHandler")]
    pub(crate) fn measure_delays(&self, oscillators: Oscillators, mut delays: Delays<'_>) {
        self.sample(oscillators, delays.averages.write_samples, &mut delays);
        delays.settle(self.soc_type, self.ranks, self.soc_type == SocType::Mariko);
        // Upstream does not do this for memory with one rank on Erista.
        if self.soc_type == SocType::Mariko || self.ranks == 2 {
            *delays.trained = *delays.current;
        }
    }

    /// Lets one more sample change the averages. Returns the largest change.
    #[doc(alias = "PeriodicCompensationRoutine")]
    pub(crate) fn track_drift(&self, oscillators: Oscillators, mut delays: Delays<'_>) -> u32 {
        self.run_oscillators(oscillators);
        for rank in 0..self.ranks {
            let counts = self.read_oscillators(rank);
            delays.weigh(self.soc_type, oscillators, rank, counts);
        }
        delays.settle(self.soc_type, self.ranks, false)
    }

    /// Hands the test data to the controller.
    pub(crate) fn write_pattern(&self, index: u32) {
        let pattern = &PATTERNS[index as usize];
        for (index, (&data, &inversion)) in (0..).zip(pattern.data.iter().zip(&pattern.inversion)) {
            let data = u32::from_le_bytes([data; 4]);
            self.emc().write(emc::TRAINING_PATRAM_DQ, data);
            let inversion = inversion.into();
            self.emc().write(emc::TRAINING_PATRAM_DMI, inversion);
            self.emc().write(emc::TRAINING_PATRAM_CTRL, 1 << 31 | index);
        }
    }
}

/// Where the results of a training go, and changes for some of them.
pub(crate) struct Results<'a> {
    pub(crate) trims: &'a mut Trims,
    pub(crate) trim_channels: &'a mut ChannelTrims,
    pub(crate) burst_channels: &'a mut ChannelBurst,
    pub(crate) corrections: &'a [u32; 12],
}

impl<H: TrainingHardware> Controller<'_, H> {
    /// Reads the delays for the pairs of bytes of a rank.
    pub(crate) fn save_pairs(&self, first: Register<Emc>, rank: usize, delays: &mut [u32; 4]) {
        for (pair, delay) in delays.iter_mut().enumerate() {
            let emc = self.hardware.emc_channel(pair / 2);
            *delay = emc.read(Trims::pair_register(first, rank, pair));
        }
    }

    /// Reads the delays for all lines of a rank.
    fn save_lines(&self, first: Register<Emc>, rank: usize, delays: &mut [LineDelays; 8]) {
        for (byte, delays) in delays.iter_mut().enumerate() {
            let emc = self.hardware.emc_channel(byte / 4);
            for (part, delay) in delays.iter_mut().enumerate() {
                *delay = emc.read(Trims::line_register(first, rank, byte, part));
            }
        }
    }

    /// Runs `read` while reads return what is in the shadow registers, which is
    /// where the training leaves its results.
    pub(crate) fn read_shadow(&self, read: impl FnOnce()) {
        const READ_MUX_ASSEMBLY: u32 = 1;

        let debug = self.emc().read(emc::DBG);
        self.emc().write(emc::DBG, debug | READ_MUX_ASSEMBLY);
        read();
        self.emc().write(emc::DBG, debug);
    }

    /// Copies the results for everything except for QUSE from the registers.
    pub(crate) fn save_results(&self, training: Training, results: Results<'_>) {
        let all_lines = training.has(Training::BIT_LEVEL);
        if training.has(Training::COMMAND) {
            self.save_command(results.trims, results.trim_channels, all_lines);
        }
        if training.has(Training::COMMAND_VREF) {
            self.save_mode_registers(emc::TRAINING_OPT_CA_VREF, 0x080C_0000, |channel, values| {
                results.burst_channels.0[0][channel] = values[0];
                results.burst_channels.0[1][channel] = values[1];
            });
        }
        if training.has(Training::READ) {
            for rank in 0..self.ranks {
                let strobes = &mut results.trims.input_strobes[rank];
                self.save_pairs(Trims::INPUT_STROBES, rank, strobes);
                if all_lines {
                    let lines = &mut results.trims.input_lines[rank];
                    self.save_lines(Trims::INPUT_LINES, rank, lines);
                }
            }
            if training.has(Training::READ_VREF) {
                let registers = [emc::PMACRO_IB_VREF_DQ_0, emc::PMACRO_IB_VREF_DQ_1];
                let corrections = results.corrections.as_chunks::<4>().0;
                results.trims.input_vref = [0, 1].map(|index| {
                    let vref = self.reader(0).read(registers[index]) & 0x7F7F_7F7F;
                    self.correct(vref, corrections[index]) & 0x7F7F_7F7F
                });
            }
        }
        if training.has(Training::WRITE) {
            for rank in 0..self.ranks {
                results.trim_channels.data[rank] = [0, 1].map(|channel| {
                    let emc = self.hardware.emc_channel(channel);
                    emc.read(ChannelTrims::DATA[rank])
                });
                self.save_pairs(Trims::OUTPUT, rank, results.trims.output(rank));
                if all_lines {
                    let lines = results.trims.output_lines(rank);
                    self.save_lines(Trims::OUTPUT_LINES, rank, lines);
                }
            }
            if training.has(Training::WRITE_VREF) {
                let register = emc::TRAINING_OPT_DQ_OB_VREF;
                self.save_mode_registers(register, 0x080E_0000, |channel, values| {
                    let [.., a, b, c, d] = *results.corrections;
                    let (low, high) = [(a, b), (c, d)][channel];
                    // Both ranks have the same corrections.
                    let vref = values[0] & 0xFFFF | values[1] << 16;
                    let vref = self.correct(vref, [low, high, low, high]);
                    let selects = values.map(|value| value & 0xFFFF_0000);
                    results.burst_channels.0[2][channel] = selects[0] | vref & 0xFFFF;
                    results.burst_channels.0[3][channel] = selects[1] | vref >> 16;
                });
            }
        }
    }

    fn save_command(&self, trims: &mut Trims, trim_channels: &mut ChannelTrims, all_lines: bool) {
        for channel in 0..2 {
            let emc = self.hardware.emc_channel(channel);
            trim_channels.command[channel] = emc.read(ChannelTrims::COMMAND[channel]);
            let register = Trims::pair_register(Trims::OUTPUT, 0, 4 + channel);
            trims.command[channel] = emc.read(register);
        }
        if all_lines {
            for (byte, delays) in trims.command_lines.iter_mut().enumerate() {
                for (part, delay) in delays.iter_mut().enumerate() {
                    let register = Trims::line_register(Trims::COMMAND_LINES, 0, byte, part);
                    *delay = self.reader(0).read(register);
                }
            }
        }
    }

    /// Reads a reference voltage for both ranks from both channels, and turns it
    /// into writes to a mode register of the memory.
    fn save_mode_registers(
        &self,
        register: Register<Emc>,
        write: u32,
        mut save: impl FnMut(usize, [u32; 2]),
    ) {
        const FIRST_RANK: u32 = 2 << 30;
        // If there is no second rank, this write is for nobody.
        let second_rank = if self.ranks == 2 { 1 << 30 } else { 3 << 30 };
        for channel in 0..2 {
            let vref = self.hardware.emc_channel(channel).read(register);
            let values = [
                FIRST_RANK | write | vref & 0xFFFF,
                second_rank | write | vref >> 16,
            ];
            save(channel, values);
        }
    }

    /// Adds the corrections to the bytes of `value`. Bit 31 makes one negative.
    fn correct(&self, value: u32, corrections: [u32; 4]) -> u32 {
        let mut bytes = value.to_le_bytes();
        for (byte, correction) in bytes.iter_mut().zip(corrections) {
            let amount = correction.to_le_bytes()[0];
            let amount = match (correction >> 31 != 0, self.soc_type) {
                (false, _) => amount,
                // Upstream is off by one here.
                (true, SocType::Mariko) => !amount,
                (true, _) => amount.wrapping_neg(),
            };
            *byte = byte.wrapping_add(amount);
        }
        u32::from_le_bytes(bytes)
    }
}

/// Writes to mode register 13 of the memory, which has the number of the set of
/// mode registers that is in use.
pub(crate) struct SetPoints {
    /// Lets writes go to the other set.
    #[doc(alias = "mr13_flip_fspwr")]
    pub(crate) write: u32,
    /// Lets the memory use the other set.
    #[doc(alias = "mr13_flip_fspop")]
    pub(crate) select: u32,
    #[doc(alias = "mr13_catr_enable")]
    pub(crate) enable_command_training: u32,
}

impl SetPoints {
    /// `value` is the write for normal use, and `second` is true if the second
    /// set is the other one.
    pub(crate) fn new(value: u32, second: bool, ranks: usize, training: Training) -> Self {
        const RANKS: u32 = 3 << 30;

        let value = value & !0xC0;
        let (write, mut select) = if second {
            (value | 0x40, value | 0xC0)
        } else {
            (value | 0x80, value)
        };
        let mut enable_command_training = write | 1;
        if ranks == 2 {
            let (trained, other) = if training.has(Training::SECOND_RANK) {
                (1 << 31, 1 << 30)
            } else {
                (1 << 30, 1 << 31)
            };
            if training.has(Training::ANY_COMMAND) {
                select = select & !RANKS | trained;
            }
            enable_command_training = enable_command_training & !RANKS | other;
        }
        Self {
            write,
            select,
            enable_command_training,
        }
    }
}

/// Returns the value of `DBG` with the given target for direct writes.
#[doc(alias = "SetShadowBypass")]
pub(crate) fn with_write_mux(mut debug: u32, mux: DbgWriteMux) -> u32 {
    DBG_WRITE_MUX.set(&mut debug, mux);
    debug
}

/// The speed of a timing and the value of `CLK_SOURCE_EMC` for it.
#[derive(Clone, Copy)]
pub(crate) struct Clock {
    pub(crate) rate_khz: u32,
    pub(crate) source: u32,
}

impl Clock {
    pub(crate) fn source(self) -> ClkSourceEmc2xClkSrc {
        CLK_SOURCE_EMC_EMC_2X_CLK_SRC.get(self.source)
    }

    /// Returns the value of `CLK_SOURCE_EMC_DLL` for this clock.
    #[doc(alias = "ChangeDllSrc")]
    pub(crate) fn dll_source(self, setting: u32) -> u32 {
        let source = match self.source() {
            ClkSourceEmc2xClkSrc::PllmbUd => 0x400,
            ClkSourceEmc2xClkSrc::PllmUd => 0,
            _ => 0x800,
        };
        (self.source & 0xE000_00FF | setting & 0x1FFF_FF00) & !0xC00 | source
    }

    /// Returns the same clock, but from PLLMB if that is the one to use.
    pub(crate) fn with_pll(mut self, use_pllmb: bool) -> Self {
        use ClkSourceEmc2xClkSrc::{PllmOut0, PllmUd, PllmbOut0, PllmbUd};

        let source = match self.source() {
            PllmUd | PllmbUd if use_pllmb => PllmbUd,
            PllmOut0 | PllmbOut0 if use_pllmb => PllmbOut0,
            source => source,
        };
        CLK_SOURCE_EMC_EMC_2X_CLK_SRC.set(&mut self.source, source);
        self
    }

    /// Returns true if the PLL has to run at another speed for `next`. This can
    /// be wrong by one percent.
    #[doc(alias = "PllReprogram")]
    pub(crate) fn needs_pll_change(self, next: Self) -> bool {
        use ClkSourceEmc2xClkSrc::{PllmOut0, PllmUd, PllmbUd};

        let (source, next_source) = (self.source(), next.source());
        let is_pllm = |source| matches!(source, PllmOut0 | PllmUd);
        if source != next_source && !(is_pllm(source) && is_pllm(next_source)) {
            return true;
        }
        // In halves of a kilohertz, before the divider.
        let pll_rate = |clock: Self| {
            let divisor = match clock.source() {
                PllmUd | PllmbUd => 0,
                _ => CLK_SOURCE_EMC_EMC_2X_CLK_DIVISOR.get(clock.source),
            };
            u64::from(clock.rate_khz) * u64::from(2 + divisor)
        };
        let (rate, next_rate) = (pll_rate(self), pll_rate(next));
        rate * 100 > next_rate * 101 || rate * 100 < next_rate * 99
    }
}
