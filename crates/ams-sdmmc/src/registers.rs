// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Registers of one SDMMC controller: the ones of the SD host controller
//! standard and the ones that Tegra adds.

use ams_reg::{fields, registers, values};
use ams_tegra::{State, Switch};

registers! {
    /// One SDMMC controller.
    pub block Sdmmc: 0x200;

    DMA_ADDRESS = 0x000;
    BLOCK_SIZE: u16 = 0x004;
    BLOCK_COUNT: u16 = 0x006;
    ARGUMENT = 0x008;
    TRANSFER_MODE: u16 = 0x00C;
    COMMAND: u16 = 0x00E;
    RESPONSE0 = 0x010;
    RESPONSE1 = 0x014;
    RESPONSE2 = 0x018;
    RESPONSE3 = 0x01C;
    BUFFER = 0x020;
    PRESENT_STATE = 0x024;
    HOST_CONTROL: u8 = 0x028;
    POWER_CONTROL: u8 = 0x029;
    BLOCK_GAP_CONTROL: u8 = 0x02A;
    WAKE_UP_CONTROL: u8 = 0x02B;
    CLOCK_CONTROL: u16 = 0x02C;
    TIMEOUT_CONTROL: u8 = 0x02E;
    SOFTWARE_RESET: u8 = 0x02F;
    NORMAL_INT_STATUS: u16 = 0x030;
    ERROR_INT_STATUS: u16 = 0x032;
    NORMAL_INT_ENABLE: u16 = 0x034;
    ERROR_INT_ENABLE: u16 = 0x036;
    NORMAL_SIGNAL_ENABLE: u16 = 0x038;
    ERROR_SIGNAL_ENABLE: u16 = 0x03A;
    ACMD12_ERR: u16 = 0x03C;
    HOST_CONTROL2: u16 = 0x03E;
    CAPABILITIES = 0x040;
    CAPABILITIES_1 = 0x044;
    MAX_CURRENT = 0x048;
    SET_ACMD12_ERROR: u16 = 0x050;
    SET_INT_ERROR: u16 = 0x052;
    ADMA_ERROR: u8 = 0x054;
    ADMA_ADDRESS = 0x058;
    UPPER_ADMA_ADDRESS = 0x05C;
    PRESET_FOR_INIT: u16 = 0x060;
    PRESET_FOR_DEFAULT: u16 = 0x062;
    PRESET_FOR_HIGH: u16 = 0x064;
    PRESET_FOR_SDR12: u16 = 0x066;
    PRESET_FOR_SDR25: u16 = 0x068;
    PRESET_FOR_SDR50: u16 = 0x06A;
    PRESET_FOR_SDR104: u16 = 0x06C;
    PRESET_FOR_DDR50: u16 = 0x06E;
    SLOT_INT_STATUS: u16 = 0x0FC;
    HOST_VERSION: u16 = 0x0FE;

    VENDOR_CLOCK_CNTRL = 0x100;
    VENDOR_SYS_SW_CNTRL = 0x104;
    VENDOR_ERR_INTR_STATUS = 0x108;
    VENDOR_CAP_OVERRIDES = 0x10C;
    VENDOR_BOOT_CNTRL = 0x110;
    VENDOR_BOOT_ACK_TIMEOUT = 0x114;
    VENDOR_BOOT_DAT_TIMEOUT = 0x118;
    VENDOR_DEBOUNCE_COUNT = 0x11C;
    VENDOR_MISC_CNTRL = 0x120;
    MAX_CURRENT_OVERRIDE = 0x124;
    MAX_CURRENT_OVERRIDE_HI = 0x128;
    VENDOR_IO_TRIM_CNTRL = 0x1AC;
    /// Only in SDMMC2 and SDMMC4.
    VENDOR_DLLCAL_CFG = 0x1B0;
    /// Only in SDMMC2 and SDMMC4.
    VENDOR_DLL_CTRL0 = 0x1B4;
    /// Only in SDMMC2 and SDMMC4.
    VENDOR_DLL_CTRL1 = 0x1B8;
    /// Only in SDMMC2 and SDMMC4.
    VENDOR_DLLCAL_CFG_STA = 0x1BC;
    VENDOR_TUNING_CNTRL0 = 0x1C0;
    VENDOR_TUNING_CNTRL1 = 0x1C4;
    VENDOR_TUNING_STATUS0 = 0x1C8;
    VENDOR_TUNING_STATUS1 = 0x1CC;
    VENDOR_CLK_GATE_HYSTERESIS_COUNT = 0x1D0;
    VENDOR_PRESET_VAL0 = 0x1D4;
    VENDOR_PRESET_VAL1 = 0x1D8;
    VENDOR_PRESET_VAL2 = 0x1DC;
    SDMEMCOMPPADCTRL = 0x1E0;
    AUTO_CAL_CONFIG = 0x1E4;
    AUTO_CAL_INTERVAL = 0x1E8;
    AUTO_CAL_STATUS = 0x1EC;
    IO_SPARE = 0x1F0;
    SDMMCA_MCCIF_FIFOCTRL = 0x1F4;
    TIMEOUT_WCOAL_SDMMCA = 0x1F8;
}

/// The most blocks that one transfer can have.
#[doc(alias = "BlockCountMax")]
pub const MAX_BLOCK_COUNT: u16 = 0xFFFF;
#[doc(alias = "SdHostStandardBlockSizeTransferBlockSizeMax")]
pub const MAX_BLOCK_SIZE: usize = 0xFFF;
#[doc(alias = "SdHostStandardCommandIndexMax")]
pub const MAX_COMMAND_INDEX: u8 = 0x3F;
/// A transfer pauses at every multiple of this address until it gets a new one.
pub const SDMA_BUFFER_BOUNDARY: u64 = 512 * 1024;

fields! {
    Sdmmc:

    BLOCK_SIZE_TRANSFER_BLOCK_SIZE = 0, 12;
    BLOCK_SIZE_SDMA_BUFFER_BOUNDARY: SdmaBufferBoundary = 12;

    TRANSFER_MODE_DMA_ENABLE: Switch = 0;
    TRANSFER_MODE_BLOCK_COUNT_ENABLE: Switch = 1;
    TRANSFER_MODE_AUTO_CMD_ENABLE: AutoCommand = 2;
    TRANSFER_MODE_DATA_TRANSFER_DIRECTION: DataDirection = 4;
    TRANSFER_MODE_MULTI_BLOCK_SELECT: BlockSelect = 5;

    COMMAND_RESPONSE_TYPE: ResponseLength = 0;
    COMMAND_CRC_CHECK: Switch = 3;
    COMMAND_INDEX_CHECK: Switch = 4;
    COMMAND_DATA_PRESENT: DataPresent = 5;
    COMMAND_COMMAND_INDEX = 8, 6;

    PRESENT_STATE_COMMAND_INHIBIT_CMD: Inhibit = 0;
    PRESENT_STATE_COMMAND_INHIBIT_DAT: Inhibit = 1;
    PRESENT_STATE_DAT0_LINE_SIGNAL_LEVEL: Level = 20;
    PRESENT_STATE_DAT1_LINE_SIGNAL_LEVEL: Level = 21;
    PRESENT_STATE_DAT2_LINE_SIGNAL_LEVEL: Level = 22;
    PRESENT_STATE_DAT3_LINE_SIGNAL_LEVEL: Level = 23;
    PRESENT_STATE_DAT0_3_LINE_SIGNAL_LEVEL = 20, 4;

    HOST_CONTROL_DATA_TRANSFER_WIDTH: DataWidth = 1;
    HOST_CONTROL_HIGH_SPEED_ENABLE: HighSpeed = 2;
    HOST_CONTROL_DMA_SELECT: DmaSelect = 3;
    HOST_CONTROL_EXTENDED_DATA_TRANSFER_WIDTH: ExtendedDataWidth = 5;

    POWER_CONTROL_SD_BUS_POWER_FOR_VDD1: ams_tegra::Power = 0;
    POWER_CONTROL_SD_BUS_VOLTAGE_SELECT_FOR_VDD1: BusVoltage = 1;

    CLOCK_CONTROL_INTERNAL_CLOCK_ENABLE: InternalClock = 0;
    CLOCK_CONTROL_INTERNAL_CLOCK_STABLE: Ready = 1;
    CLOCK_CONTROL_SD_CLOCK_ENABLE: Switch = 2;
    CLOCK_CONTROL_CLOCK_GENERATOR_SELECT: ClockGenerator = 5;
    CLOCK_CONTROL_UPPER_BITS_OF_SDCLK_FREQUENCY_SELECT = 6, 2;
    CLOCK_CONTROL_SDCLK_FREQUENCY_SELECT = 8, 8;

    TIMEOUT_CONTROL_DATA_TIMEOUT_COUNTER = 0, 4;

    SOFTWARE_RESET_FOR_ALL: Reset = 0;
    SOFTWARE_RESET_FOR_CMD: Reset = 1;
    SOFTWARE_RESET_FOR_DAT: Reset = 2;

    NORMAL_INTERRUPT_STATUS_COMMAND_COMPLETE: bool = 0;
    NORMAL_INTERRUPT_STATUS_TRANSFER_COMPLETE: bool = 1;
    NORMAL_INTERRUPT_STATUS_DMA_INTERRUPT: bool = 3;
    NORMAL_INTERRUPT_STATUS_ERROR_INTERRUPT: bool = 15;

    ERROR_INTERRUPT_STATUS_COMMAND_TIMEOUT: bool = 0;
    ERROR_INTERRUPT_STATUS_COMMAND_CRC: bool = 1;
    ERROR_INTERRUPT_STATUS_COMMAND_END_BIT: bool = 2;
    ERROR_INTERRUPT_STATUS_COMMAND_INDEX: bool = 3;
    ERROR_INTERRUPT_STATUS_DATA_TIMEOUT: bool = 4;
    ERROR_INTERRUPT_STATUS_DATA_CRC: bool = 5;
    ERROR_INTERRUPT_STATUS_DATA_END_BIT: bool = 6;
    ERROR_INTERRUPT_STATUS_AUTO_CMD: bool = 8;

    AUTO_CMD_ERROR_AUTO_CMD_TIMEOUT: bool = 1;
    AUTO_CMD_ERROR_AUTO_CMD_CRC: bool = 2;
    AUTO_CMD_ERROR_AUTO_CMD_END_BIT: bool = 3;
    AUTO_CMD_ERROR_AUTO_CMD_INDEX: bool = 4;

    NORMAL_INTERRUPT_COMMAND_COMPLETE: Interrupt = 0;
    NORMAL_INTERRUPT_TRANSFER_COMPLETE: Interrupt = 1;
    NORMAL_INTERRUPT_DMA_INTERRUPT: Interrupt = 3;
    NORMAL_INTERRUPT_BUFFER_READ_READY: Interrupt = 5;

    ERROR_INTERRUPT_COMMAND_TIMEOUT_ERROR: Interrupt = 0;
    ERROR_INTERRUPT_COMMAND_CRC_ERROR: Interrupt = 1;
    ERROR_INTERRUPT_COMMAND_END_BIT_ERROR: Interrupt = 2;
    ERROR_INTERRUPT_COMMAND_INDEX_ERROR: Interrupt = 3;
    ERROR_INTERRUPT_DATA_TIMEOUT_ERROR: Interrupt = 4;
    ERROR_INTERRUPT_DATA_CRC_ERROR: Interrupt = 5;
    ERROR_INTERRUPT_DATA_END_BIT_ERROR: Interrupt = 6;
    ERROR_INTERRUPT_AUTO_CMD_ERROR: Interrupt = 8;

    HOST_CONTROL2_UHS_MODE_SELECT: UhsMode = 0;
    HOST_CONTROL2_1_8V_SIGNALING_ENABLE: Signaling = 3;
    HOST_CONTROL2_EXECUTE_TUNING: Tuning = 6;
    HOST_CONTROL2_SAMPLING_CLOCK: SamplingClock = 7;
    HOST_CONTROL2_HOST_VERSION_4_ENABLE: HostVersion = 12;
    HOST_CONTROL2_64_BIT_ADDRESSING: Addressing = 13;
    HOST_CONTROL2_PRESET_VALUE_ENABLE: PresetValue = 15;

    CAPABILITIES_64_BIT_SYSTEM_ADDRESS_SUPPORT_FOR_V3: bool = 28;

    VENDOR_CLOCK_CNTRL_SPI_MODE_CLKEN_OVERRIDE: ClockEnableOverride = 2;
    VENDOR_CLOCK_CNTRL_TAP_VAL = 16, 8;
    VENDOR_CLOCK_CNTRL_TRIM_VAL = 24, 5;

    VENDOR_CAP_OVERRIDES_DQS_TRIM_VAL = 8, 6;

    VENDOR_IO_TRIM_CNTRL_SEL_VREG = 2, 1;

    VENDOR_DLLCAL_CFG_CALIBRATE: Switch = 31;

    VENDOR_DLLCAL_CFG_STA_DLL_CAL_ACTIVE: Calibration = 31;

    VENDOR_TUNING_CNTRL0_MUL_M = 6, 7;
    VENDOR_TUNING_CNTRL0_NUM_TUNING_ITERATIONS: TuningIterations = 13;
    VENDOR_TUNING_CNTRL0_TAP_VALUE_UPDATED_BY_HW: TapUpdate = 17;

    SDMEMCOMPPADCTRL_SDMMC2TMC_CFG_SDMEMCOMP_VREF_SEL = 0, 4;
    SDMEMCOMPPADCTRL_PAD_E_INPUT_OR_E_PWRD = 31, 1;

    AUTO_CAL_CONFIG_AUTO_CAL_PU_OFFSET = 0, 7;
    AUTO_CAL_CONFIG_AUTO_CAL_PD_OFFSET = 8, 7;
    AUTO_CAL_CONFIG_AUTO_CAL_ENABLE: State = 29;
    AUTO_CAL_CONFIG_AUTO_CAL_START: State = 31;

    AUTO_CAL_STATUS_AUTO_CAL_PULLUP = 0, 7;
    AUTO_CAL_STATUS_AUTO_CAL_ACTIVE: Activity = 31;

    IO_SPARE_SPARE_OUT_3: CommandDelay = 19;
}

values! {
    pub enum SdmaBufferBoundary { Kib4, Kib8, Kib16, Kib32, Kib64, Kib128, Kib256, Kib512 }

    pub enum AutoCommand { Disable, Cmd12Enable, Cmd23Enable, AutoSelect }

    pub enum DataDirection { Write, Read }

    pub enum BlockSelect { SingleBlock, MultiBlock }

    pub enum ResponseLength { None, Bits136, Bits48, Bits48CheckBusy }

    pub enum DataPresent { NoData, Data }

    pub enum Inhibit { Ready, NotReady }

    pub enum Level { Low, High }

    pub enum DataWidth { OneBit, FourBit }

    pub enum HighSpeed { NormalSpeed, HighSpeed }

    pub enum DmaSelect { Sdma, Reserved1, Adma2, Adma2OrAdma3 }

    pub enum ExtendedDataWidth { UseDataTransferWidth, EightBit }

    pub enum BusVoltage {
        Reserved0, Reserved1, Reserved2, Reserved3, Reserved4, V1_8, V3_0, V3_3,
    }

    pub enum InternalClock { Stop, Oscillate }

    pub enum Ready { NotReady, Ready }

    pub enum ClockGenerator { DividedClock, ProgrammableClock }

    pub enum Reset { Work, Reset }

    pub enum Interrupt { Masked, Enabled }

    pub enum UhsMode { Sdr12, Sdr25, Sdr50, Sdr104, Ddr50, Hs400, Rsvd6, UhsIi }

    pub enum Signaling { V3_3, V1_8 }

    pub enum Tuning { Completed, Execute }

    pub enum SamplingClock { FixedClock, TunedClock }

    pub enum HostVersion { Version300Compatible, Version4 }

    pub enum Addressing { Bits32, Bits64 }

    pub enum PresetValue { HostDriver, AutomaticSelection }

    pub enum ClockEnableOverride { Normal, Override }

    pub enum Calibration { Done, Running }

    pub enum TuningIterations {
        Tries40, Tries64, Tries128, Tries192, Tries256, Reserved5, Reserved6, Reserved7,
    }

    pub enum TapUpdate { NotUpdatedByHw, UpdatedByHw }

    pub enum Activity { Inactive, Active }

    pub enum CommandDelay { TwoCycles, OneCycle }
}

impl UhsMode {
    /// HS200 of the eMMC standard has the same timing as SDR104.
    pub const HS200: Self = Self::Sdr104;
}
