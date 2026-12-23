// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::mem::offset_of;

use ams_exo_boot::{EristaSdramParams, MarikoSdramParams, MemoryType, layout};
use ams_exo_soc::fuse::SocType;
use ams_exo_soc::pmc::{PowerController, SecureRegister};
use ams_reg::{Block, Register, Registers};
use ams_tegra::ahb_arbc::{ARBITRATION_XBAR_CTRL, ARBITRATION_XBAR_CTRL_MEM_INIT_DONE};
use ams_tegra::apb_misc::ApbMisc;
use ams_tegra::clkrst::{self, ClkRst, Device, PllLock};
use ams_tegra::emc::Emc;
use ams_tegra::mc::Mc;
use ams_tegra::pmc::Pmc;
use ams_tegra::{Switch, emc, mc, pmc};

use crate::{SdramHardware, SdramParams, scratch};

/// Starts the memory and saves `params` for the next wake up.
///
/// The memory must be off, as it is after a reset. `params` must be for the
/// installed memory. Afterwards they have the changes that the boot ROM needs.
#[doc(alias = "InitializeSdram")]
pub fn initialize(hardware: &impl SdramHardware, params: &mut SdramParams) {
    let setup = Setup { hardware, params };
    setup.power_on();
    setup.start_clocks();
    setup.program_pads();
    setup.program_memory_controller();
    setup.program_timings();
    setup.start_memory();
    setup.start_refresh();

    scratch::save(hardware.pmc(), params);
    PowerController::new(hardware.pmc()).lock(SecureRegister::DRAM_PARAMETERS);
}

/// A register and the parameter that goes into it unchanged.
struct Copy {
    register: u16,
    word: u16,
}

impl Copy {
    const fn new<B: Block>(register: Register<B>, offset: usize) -> Self {
        Self {
            register: register.offset() as u16,
            word: (offset / size_of::<u32>()) as u16,
        }
    }
}

/// Writes parameters that both SoCs have to registers, in the given order.
macro_rules! copy {
    ($self:ident.$block:ident: $($register:ident = $field:ident),+ $(,)?) => {
        $self.copy($self.hardware.$block(), match $self.params {
            SdramParams::Erista(_) => const { &[
                $(Copy::new($block::$register, offset_of!(EristaSdramParams, $field))),+
            ] },
            SdramParams::Mariko(_) => const { &[
                $(Copy::new($block::$register, offset_of!(MarikoSdramParams, $field))),+
            ] },
        })
    };
}

/// Writes parameters that only one SoC has.
macro_rules! copy_from {
    ($params:ident: $emc:ident; $($register:ident = $field:ident),+ $(,)?) => {{
        $($emc.write(emc::$register, $params.$field);)+
    }};
}

/// Reads a parameter that both SoCs have.
macro_rules! param {
    ($self:ident.$field:ident) => {
        match $self.params {
            SdramParams::Erista(params) => params.$field,
            SdramParams::Mariko(params) => params.$field,
        }
    };
}

struct Setup<'a, H> {
    hardware: &'a H,
    params: &'a SdramParams,
}

impl<H: SdramHardware> Setup<'_, H> {
    fn copy<B: Block>(&self, registers: &impl Registers<B>, copies: &[Copy]) {
        let words = self.params.words();
        for copy in copies {
            let register = Register::<B>::new(usize::from(copy.register));
            registers.write(register, words[usize::from(copy.word)]);
        }
    }

    /// Writes a register that the parameters name by its address. Zero stands
    /// for no register.
    ///
    /// # Panics
    ///
    /// Panics if the address is not in one of the blocks that take part in the
    /// start of the memory.
    #[doc(alias = "SpareWrite")]
    fn write_spare(&self, address: u32, value: u32) {
        fn register<B: Block>(address: u32, base: u64) -> Option<Register<B>> {
            let offset = u64::from(address).checked_sub(base)? as usize;
            (offset < B::SIZE).then(|| Register::new(offset))
        }

        if address == 0 {
            return;
        }
        if let Some(register) = register::<Emc>(address, emc::PHYSICAL_ADDRESS as u64) {
            self.hardware.emc().write(register, value);
        } else if let Some(register) =
            register::<Mc>(address, layout::PHYSICAL_DEVICE_MEMORY_CONTROLLER.start())
        {
            self.hardware.mc().write(register, value);
        } else if let Some(register) = register::<Pmc>(address, layout::PHYSICAL_DEVICE_PMC.start())
        {
            self.hardware.pmc().write(register, value);
        } else if let Some(register) =
            register::<ClkRst>(address, layout::PHYSICAL_DEVICE_CLK_RST.start())
        {
            self.hardware.clk_rst().write(register, value);
        } else if let Some(register) =
            register::<ApbMisc>(address, layout::PHYSICAL_DEVICE_APB_MISC.start())
        {
            self.hardware.apb_misc().write(register, value);
        } else {
            panic!("unexpected register {address:#x} in the memory settings");
        }
    }

    fn wait(&self, us: u32) {
        self.hardware.wait_us(us);
    }

    fn update_timing(&self) {
        self.hardware.emc().write(emc::TIMING_CONTROL, 1);
    }

    fn is_memory(&self, memory_type: MemoryType) -> bool {
        param!(self.memory_type) == memory_type
    }

    fn power_on(&self) {
        let pmc = self.hardware.pmc();
        let is_erista = matches!(self.params, SdramParams::Erista(_));
        self.hardware.enable_vdd_memory(if is_erista {
            SocType::Erista
        } else {
            SocType::Mariko
        });

        pmc.write(pmc::VDDP_SEL, param!(self.pmc_vddp_sel));
        self.wait(param!(self.pmc_vddp_sel_wait));

        if is_erista {
            pmc.write(pmc::DDR_PWR, pmc.read(pmc::DDR_PWR));
        }

        copy!(self.pmc:
            NO_IOPOWER = pmc_no_io_power,
            REG_SHORT = pmc_reg_short,
            DDR_CNTRL = pmc_ddr_cntrl,
        );
        self.write_spare(param!(self.emc_bct_spare0), param!(self.emc_bct_spare1));
    }

    fn start_clocks(&self) {
        match self.params {
            SdramParams::Erista(params) => self.start_clocks_erista(params),
            SdramParams::Mariko(params) => self.start_clocks_mariko(params),
        }
    }

    fn start_clocks_erista(&self, params: &EristaSdramParams) {
        let clk_rst = self.hardware.clk_rst();
        let pmc = self.hardware.pmc();

        // Cut the power of the pins that are not in use, then start the
        // regulators for the termination voltage and the bandgaps.
        let dpd3 = params.emc_pmc_scratch1 & 0x3FFF_FFFF | 0x8000_0000;
        pmc.write(pmc::IO_DPD3_REQ, (dpd3 ^ 0xFFFF) & 0xC000_FFFF);
        self.wait(params.pmc_io_dpd3_req_wait);

        let dpd4 = params.emc_pmc_scratch2 & 0x3FFF_FFFF | 0x8000_0000;
        pmc.write(pmc::IO_DPD4_REQ, (dpd4 ^ 0x3FFF_0000) & 0xFFFF_0000);
        self.wait(params.pmc_io_dpd4_req_wait);
        pmc.write(pmc::IO_DPD4_REQ, (dpd4 ^ 0xFFFF) & 0xC000_FFFF);
        self.wait(params.pmc_io_dpd4_req_wait);

        pmc.write(pmc::WEAK_BIAS, 0);
        self.wait(1);

        self.start_pll_m(params);

        // The clock source has a copy of the bit that tells if both controllers
        // run at the same speed.
        let is_same_frequency = params.mc_emem_arb_misc0 >> 11 & 0x1_0000;
        clk_rst.write(
            clkrst::CLK_SOURCE_EMC,
            params.emc_clock_source & !0x1_0000 | is_same_frequency,
        );
        if params.emc_clock_source_dll != 0 {
            clk_rst.write(clkrst::CLK_SOURCE_EMC_DLL, params.emc_clock_source_dll);
        }
        if params.clear_clk2_mc1 != 0 {
            let mc1 = Device::MC1.value(Switch::Enable);
            clk_rst.write_fields(clkrst::CLK_ENB_W_CLR, mc1);
        }

        let controllers = Device::EMC.value(Switch::Enable) | Device::MEM.value(Switch::Enable);
        clk_rst.write_fields(clkrst::CLK_ENB_H_SET, controllers);
        let dll = Device::EMC_DLL.value(Switch::Enable);
        clk_rst.write_fields(clkrst::CLK_ENB_X_SET, dll);
        clk_rst.write_fields(clkrst::RST_DEV_H_CLR, controllers);

        copy!(self.emc:
            PMACRO_VTTGEN_CTRL_0 = emc_pmacro_vttgen_ctrl0,
            PMACRO_VTTGEN_CTRL_1 = emc_pmacro_vttgen_ctrl1,
            PMACRO_VTTGEN_CTRL_2 = emc_pmacro_vttgen_ctrl2,
        );
        self.update_timing();
        self.wait(1);

        self.select_write_mux(params.emc_dbg, params.emc_dbg_write_mux);
        self.write_spare(params.emc_bct_spare2, params.emc_bct_spare3);
    }

    fn start_pll_m(&self, params: &EristaSdramParams) {
        let clk_rst = self.hardware.clk_rst();
        clk_rst.write(clkrst::PLLM_MISC1, params.pll_m_setup_control);
        clk_rst.write(clkrst::PLLM_MISC2, 0);
        for enable in [Switch::Disable, Switch::Enable] {
            clk_rst.write_fields(
                clkrst::PLLM_BASE,
                clkrst::PLLM_BASE_PLLM_ENABLE.value(enable)
                    | clkrst::PLLM_BASE_PLLM_DIVP.value(params.pll_m_post_divider)
                    | clkrst::PLLM_BASE_PLLM_DIVN.value(params.pll_m_feedback_divider)
                    | clkrst::PLLM_BASE_PLLM_DIVM.value(params.pll_m_input_divider),
            );
        }

        let start = self.hardware.now_us();
        loop {
            if clk_rst.get(clkrst::PLLM_BASE, clkrst::PLLM_BASE_PLLM_LOCK) == PllLock::Lock {
                self.wait(10);
                break;
            }
            if self.hardware.now_us().wrapping_sub(start) >= PLL_M_TIMEOUT_US {
                break;
            }
        }
    }

    fn start_clocks_mariko(&self, params: &MarikoSdramParams) {
        let pmc = self.hardware.pmc();
        self.write_spare(params.emc_bct_spare0, params.emc_bct_spare1);
        if params.clk_rst_controller_pllm_misc2_override_enable != 0 {
            let value = params.clk_rst_controller_pllm_misc2_override;
            self.hardware.clk_rst().write(clkrst::PLLM_MISC2, value);
        }

        // Cut the power of the pins that are not in use, then start the
        // regulators for the termination voltage and the bandgaps.
        let unused = !params.emc_pmc_scratch1;
        pmc.write(
            pmc::WEAK_BIAS,
            (unused & 0xFFF) << 18 | (unused & 0x1000) << 19 | (unused & 0x8000) << 15,
        );
        pmc.write(pmc::IO_DPD3_REQ, 0x8000_0000 | unused & 0x9FFF);
        self.wait(params.pmc_io_dpd3_req_wait);

        let unused = !params.emc_pmc_scratch2;
        pmc.write(pmc::IO_DPD4_REQ, 0x8000_0000 | unused & 0x3FFF_0000);
        self.wait(params.pmc_io_dpd4_req_wait);
        pmc.write(pmc::IO_DPD4_REQ, 0x8000_0000 | unused & 0x1FFF);
        self.wait(1);
    }

    /// Lets writes go to the active registers instead of the shadow registers.
    fn select_write_mux(&self, dbg: u32, write_mux: u32) {
        let mux = emc::DBG_WRITE_MUX.raw_value(write_mux);
        self.hardware.emc().write(emc::DBG, dbg | mux.bits());
    }

    fn program_pads(&self) {
        let emc = self.hardware.emc();
        copy!(self.emc:
            FBIO_CFG7 = emc_fbio_cfg7,
            CMD_MAPPING_CMD0_0 = emc_cmd_mapping_cmd0_0,
            CMD_MAPPING_CMD0_1 = emc_cmd_mapping_cmd0_1,
            CMD_MAPPING_CMD0_2 = emc_cmd_mapping_cmd0_2,
            CMD_MAPPING_CMD1_0 = emc_cmd_mapping_cmd1_0,
            CMD_MAPPING_CMD1_1 = emc_cmd_mapping_cmd1_1,
            CMD_MAPPING_CMD1_2 = emc_cmd_mapping_cmd1_2,
            CMD_MAPPING_CMD2_0 = emc_cmd_mapping_cmd2_0,
            CMD_MAPPING_CMD2_1 = emc_cmd_mapping_cmd2_1,
            CMD_MAPPING_CMD2_2 = emc_cmd_mapping_cmd2_2,
            CMD_MAPPING_CMD3_0 = emc_cmd_mapping_cmd3_0,
            CMD_MAPPING_CMD3_1 = emc_cmd_mapping_cmd3_1,
            CMD_MAPPING_CMD3_2 = emc_cmd_mapping_cmd3_2,
            CMD_MAPPING_BYTE = emc_cmd_mapping_byte,
            PMACRO_BRICK_MAPPING_0 = emc_pmacro_brick_mapping0,
            PMACRO_BRICK_MAPPING_1 = emc_pmacro_brick_mapping1,
            PMACRO_BRICK_MAPPING_2 = emc_pmacro_brick_mapping2,
        );

        match self.params {
            SdramParams::Erista(params) => {
                let value = params.emc_pmacro_brick_ctrl_rfu1 | !0x0112_0112;
                emc.write(emc::PMACRO_BRICK_CTRL_RFU1, value & 0x1FFF_1FFF);
            }
            SdramParams::Mariko(params) => self.program_pad_supplies(params),
        }

        copy!(self.emc:
            CONFIG_SAMPLE_DELAY = emc_config_sample_delay,
            FBIO_CFG8 = emc_fbio_cfg8,
            SWIZZLE_RANK0_BYTE0 = emc_swizzle_rank0_byte0,
            SWIZZLE_RANK0_BYTE1 = emc_swizzle_rank0_byte1,
            SWIZZLE_RANK0_BYTE2 = emc_swizzle_rank0_byte2,
            SWIZZLE_RANK0_BYTE3 = emc_swizzle_rank0_byte3,
            SWIZZLE_RANK1_BYTE0 = emc_swizzle_rank1_byte0,
            SWIZZLE_RANK1_BYTE1 = emc_swizzle_rank1_byte1,
            SWIZZLE_RANK1_BYTE2 = emc_swizzle_rank1_byte2,
            SWIZZLE_RANK1_BYTE3 = emc_swizzle_rank1_byte3,
        );
        self.write_spare(param!(self.emc_bct_spare6), param!(self.emc_bct_spare7));
        copy!(self.emc:
            XM2COMPPADCTRL = emc_xm2_comp_pad_ctrl,
            XM2COMPPADCTRL2 = emc_xm2_comp_pad_ctrl2,
            XM2COMPPADCTRL3 = emc_xm2_comp_pad_ctrl3,
            AUTO_CAL_CONFIG2 = emc_auto_cal_config2,
            AUTO_CAL_CONFIG3 = emc_auto_cal_config3,
            AUTO_CAL_CONFIG4 = emc_auto_cal_config4,
            AUTO_CAL_CONFIG5 = emc_auto_cal_config5,
            AUTO_CAL_CONFIG6 = emc_auto_cal_config6,
            AUTO_CAL_CONFIG7 = emc_auto_cal_config7,
            AUTO_CAL_CONFIG8 = emc_auto_cal_config8,
            PMACRO_RX_TERM = emc_pmacro_rx_term,
            PMACRO_DQ_TX_DRV = emc_pmacro_dq_tx_drv,
            PMACRO_CA_TX_DRV = emc_pmacro_ca_tx_drv,
            PMACRO_CMD_TX_DRV = emc_pmacro_cmd_tx_drv,
            PMACRO_AUTOCAL_CFG_COMMON = emc_pmacro_autocal_cfg_common,
            AUTO_CAL_CHANNEL = emc_auto_cal_channel,
            PMACRO_ZCTRL = emc_pmacro_zctrl,
        );

        match self.params {
            SdramParams::Erista(params) => copy_from!(params: emc;
                DLL_CFG_0 = emc_dll_cfg0,
                DLL_CFG_1 = emc_dll_cfg1,
            ),
            SdramParams::Mariko(params) => copy_from!(params: emc;
                PMACRO_DLL_CFG_0 = emc_pmacro_dll_cfg0,
                PMACRO_DLL_CFG_1 = emc_pmacro_dll_cfg1,
            ),
        }
        copy!(self.emc:
            CFG_DIG_DLL_1 = emc_cfg_dig_dll_1,
            DATA_BRLSHFT_0 = emc_data_brlshft0,
            DATA_BRLSHFT_1 = emc_data_brlshft1,
            DQS_BRLSHFT_0 = emc_dqs_brlshft0,
            DQS_BRLSHFT_1 = emc_dqs_brlshft1,
            CMD_BRLSHFT_0 = emc_cmd_brlshft0,
            CMD_BRLSHFT_1 = emc_cmd_brlshft1,
            CMD_BRLSHFT_2 = emc_cmd_brlshft2,
            CMD_BRLSHFT_3 = emc_cmd_brlshft3,
            QUSE_BRLSHFT_0 = emc_quse_brlshft0,
            QUSE_BRLSHFT_1 = emc_quse_brlshft1,
            QUSE_BRLSHFT_2 = emc_quse_brlshft2,
            QUSE_BRLSHFT_3 = emc_quse_brlshft3,
        );

        // Erista gets some of the values in two steps. The first one leaves the
        // drivers of the pads off.
        let (brick_ctrl_rfu1, brick_ctrl_rfu2, cmd_pad_tx_ctrl) = match self.params {
            SdramParams::Erista(params) => (
                (params.emc_pmacro_brick_ctrl_rfu1 | !0x01BF_01BF) & 0x1FFF_1FFF,
                params.emc_pmacro_brick_ctrl_rfu2 & 0xFF7F_FF7F,
                params.emc_pmacro_cmd_pad_tx_ctrl,
            ),
            SdramParams::Mariko(params) => (
                params.emc_pmacro_brick_ctrl_rfu1,
                params.emc_pmacro_brick_ctrl_rfu2,
                params.emc_pmacro_cmd_pad_tx_ctrl & 0xEFFF_FFFF,
            ),
        };
        emc.write(emc::PMACRO_BRICK_CTRL_RFU1, brick_ctrl_rfu1);
        copy!(self.emc:
            PMACRO_PAD_CFG_CTRL = emc_pmacro_pad_cfg_ctrl,
            PMACRO_CMD_BRICK_CTRL_FDPD = emc_pmacro_cmd_brick_ctrl_fdpd,
        );
        emc.write(emc::PMACRO_BRICK_CTRL_RFU2, brick_ctrl_rfu2);
        copy!(self.emc: PMACRO_DATA_BRICK_CTRL_FDPD = emc_pmacro_data_brick_ctrl_fdpd);
        if let SdramParams::Erista(params) = self.params {
            emc.write(emc::PMACRO_BG_BIAS_CTRL_0, params.emc_pmacro_bg_bias_ctrl0);
        }
        copy!(self.emc:
            PMACRO_DATA_PAD_RX_CTRL = emc_pmacro_data_pad_rx_ctrl,
            PMACRO_CMD_PAD_RX_CTRL = emc_pmacro_cmd_pad_rx_ctrl,
            PMACRO_DATA_PAD_TX_CTRL = emc_pmacro_data_pad_tx_ctrl,
            PMACRO_DATA_RX_TERM_MODE = emc_pmacro_data_rx_term_mode,
            PMACRO_CMD_RX_TERM_MODE = emc_pmacro_cmd_rx_term_mode,
        );
        emc.write(emc::PMACRO_CMD_PAD_TX_CTRL, cmd_pad_tx_ctrl);
        copy!(self.emc:
            CFG_3 = emc_cfg3,
            PMACRO_TX_PWRD_0 = emc_pmacro_tx_pwrd0,
            PMACRO_TX_PWRD_1 = emc_pmacro_tx_pwrd1,
            PMACRO_TX_PWRD_2 = emc_pmacro_tx_pwrd2,
            PMACRO_TX_PWRD_3 = emc_pmacro_tx_pwrd3,
            PMACRO_TX_PWRD_4 = emc_pmacro_tx_pwrd4,
            PMACRO_TX_PWRD_5 = emc_pmacro_tx_pwrd5,
            PMACRO_TX_SEL_CLK_SRC_0 = emc_pmacro_tx_sel_clk_src0,
            PMACRO_TX_SEL_CLK_SRC_1 = emc_pmacro_tx_sel_clk_src1,
            PMACRO_TX_SEL_CLK_SRC_2 = emc_pmacro_tx_sel_clk_src2,
            PMACRO_TX_SEL_CLK_SRC_3 = emc_pmacro_tx_sel_clk_src3,
            PMACRO_TX_SEL_CLK_SRC_4 = emc_pmacro_tx_sel_clk_src4,
            PMACRO_TX_SEL_CLK_SRC_5 = emc_pmacro_tx_sel_clk_src5,
        );
        if let SdramParams::Mariko(params) = self.params {
            copy_from!(params: emc;
                PMACRO_PERBIT_FGCG_CTRL_0 = emc_pmacro_perbit_fgcg_ctrl0,
                PMACRO_PERBIT_FGCG_CTRL_1 = emc_pmacro_perbit_fgcg_ctrl1,
                PMACRO_PERBIT_FGCG_CTRL_2 = emc_pmacro_perbit_fgcg_ctrl2,
                PMACRO_PERBIT_FGCG_CTRL_3 = emc_pmacro_perbit_fgcg_ctrl3,
                PMACRO_PERBIT_FGCG_CTRL_4 = emc_pmacro_perbit_fgcg_ctrl4,
                PMACRO_PERBIT_FGCG_CTRL_5 = emc_pmacro_perbit_fgcg_ctrl5,
                PMACRO_PERBIT_RFU_CTRL_0 = emc_pmacro_perbit_rfu_ctrl0,
                PMACRO_PERBIT_RFU_CTRL_1 = emc_pmacro_perbit_rfu_ctrl1,
                PMACRO_PERBIT_RFU_CTRL_2 = emc_pmacro_perbit_rfu_ctrl2,
                PMACRO_PERBIT_RFU_CTRL_3 = emc_pmacro_perbit_rfu_ctrl3,
                PMACRO_PERBIT_RFU_CTRL_4 = emc_pmacro_perbit_rfu_ctrl4,
                PMACRO_PERBIT_RFU_CTRL_5 = emc_pmacro_perbit_rfu_ctrl5,
                PMACRO_PERBIT_RFU1_CTRL_0 = emc_pmacro_perbit_rfu1_ctrl0,
                PMACRO_PERBIT_RFU1_CTRL_1 = emc_pmacro_perbit_rfu1_ctrl1,
                PMACRO_PERBIT_RFU1_CTRL_2 = emc_pmacro_perbit_rfu1_ctrl2,
                PMACRO_PERBIT_RFU1_CTRL_3 = emc_pmacro_perbit_rfu1_ctrl3,
                PMACRO_PERBIT_RFU1_CTRL_4 = emc_pmacro_perbit_rfu1_ctrl4,
                PMACRO_PERBIT_RFU1_CTRL_5 = emc_pmacro_perbit_rfu1_ctrl5,
                PMACRO_DATA_PI_CTRL = emc_pmacro_data_pi_ctrl,
                PMACRO_CMD_PI_CTRL = emc_pmacro_cmd_pi_ctrl,
            );
        }
        copy!(self.emc:
            PMACRO_DDLL_BYPASS = emc_pmacro_ddll_bypass,
            PMACRO_DDLL_PWRD_0 = emc_pmacro_ddll_pwrd0,
            PMACRO_DDLL_PWRD_1 = emc_pmacro_ddll_pwrd1,
            PMACRO_DDLL_PWRD_2 = emc_pmacro_ddll_pwrd2,
            PMACRO_CMD_CTRL_0 = emc_pmacro_cmd_ctrl0,
            PMACRO_CMD_CTRL_1 = emc_pmacro_cmd_ctrl1,
            PMACRO_CMD_CTRL_2 = emc_pmacro_cmd_ctrl2,
            PMACRO_IB_VREF_DQ_0 = emc_pmacro_ib_vref_dq_0,
            PMACRO_IB_VREF_DQ_1 = emc_pmacro_ib_vref_dq_1,
            PMACRO_IB_VREF_DQS_0 = emc_pmacro_ib_vref_dqs_0,
            PMACRO_IB_VREF_DQS_1 = emc_pmacro_ib_vref_dqs_1,
            PMACRO_IB_RXRT = emc_pmacro_ib_rxrt,
            PMACRO_QUSE_DDLL_RANK0_0 = emc_pmacro_quse_ddll_rank0_0,
            PMACRO_QUSE_DDLL_RANK0_1 = emc_pmacro_quse_ddll_rank0_1,
            PMACRO_QUSE_DDLL_RANK0_2 = emc_pmacro_quse_ddll_rank0_2,
            PMACRO_QUSE_DDLL_RANK0_3 = emc_pmacro_quse_ddll_rank0_3,
            PMACRO_QUSE_DDLL_RANK0_4 = emc_pmacro_quse_ddll_rank0_4,
            PMACRO_QUSE_DDLL_RANK0_5 = emc_pmacro_quse_ddll_rank0_5,
            PMACRO_QUSE_DDLL_RANK1_0 = emc_pmacro_quse_ddll_rank1_0,
            PMACRO_QUSE_DDLL_RANK1_1 = emc_pmacro_quse_ddll_rank1_1,
            PMACRO_QUSE_DDLL_RANK1_2 = emc_pmacro_quse_ddll_rank1_2,
            PMACRO_QUSE_DDLL_RANK1_3 = emc_pmacro_quse_ddll_rank1_3,
            PMACRO_QUSE_DDLL_RANK1_4 = emc_pmacro_quse_ddll_rank1_4,
            PMACRO_QUSE_DDLL_RANK1_5 = emc_pmacro_quse_ddll_rank1_5,
        );
        if let SdramParams::Erista(params) = self.params {
            emc.write(
                emc::PMACRO_BRICK_CTRL_RFU1,
                params.emc_pmacro_brick_ctrl_rfu1,
            );
        }
        copy!(self.emc:
            PMACRO_OB_DDLL_LONG_DQ_RANK0_0 = emc_pmacro_ob_ddll_long_dq_rank0_0,
            PMACRO_OB_DDLL_LONG_DQ_RANK0_1 = emc_pmacro_ob_ddll_long_dq_rank0_1,
            PMACRO_OB_DDLL_LONG_DQ_RANK0_2 = emc_pmacro_ob_ddll_long_dq_rank0_2,
            PMACRO_OB_DDLL_LONG_DQ_RANK0_3 = emc_pmacro_ob_ddll_long_dq_rank0_3,
            PMACRO_OB_DDLL_LONG_DQ_RANK0_4 = emc_pmacro_ob_ddll_long_dq_rank0_4,
            PMACRO_OB_DDLL_LONG_DQ_RANK0_5 = emc_pmacro_ob_ddll_long_dq_rank0_5,
            PMACRO_OB_DDLL_LONG_DQ_RANK1_0 = emc_pmacro_ob_ddll_long_dq_rank1_0,
            PMACRO_OB_DDLL_LONG_DQ_RANK1_1 = emc_pmacro_ob_ddll_long_dq_rank1_1,
            PMACRO_OB_DDLL_LONG_DQ_RANK1_2 = emc_pmacro_ob_ddll_long_dq_rank1_2,
            PMACRO_OB_DDLL_LONG_DQ_RANK1_3 = emc_pmacro_ob_ddll_long_dq_rank1_3,
            PMACRO_OB_DDLL_LONG_DQ_RANK1_4 = emc_pmacro_ob_ddll_long_dq_rank1_4,
            PMACRO_OB_DDLL_LONG_DQ_RANK1_5 = emc_pmacro_ob_ddll_long_dq_rank1_5,
            PMACRO_OB_DDLL_LONG_DQS_RANK0_0 = emc_pmacro_ob_ddll_long_dqs_rank0_0,
            PMACRO_OB_DDLL_LONG_DQS_RANK0_1 = emc_pmacro_ob_ddll_long_dqs_rank0_1,
            PMACRO_OB_DDLL_LONG_DQS_RANK0_2 = emc_pmacro_ob_ddll_long_dqs_rank0_2,
            PMACRO_OB_DDLL_LONG_DQS_RANK0_3 = emc_pmacro_ob_ddll_long_dqs_rank0_3,
            PMACRO_OB_DDLL_LONG_DQS_RANK0_4 = emc_pmacro_ob_ddll_long_dqs_rank0_4,
            PMACRO_OB_DDLL_LONG_DQS_RANK0_5 = emc_pmacro_ob_ddll_long_dqs_rank0_5,
            PMACRO_OB_DDLL_LONG_DQS_RANK1_0 = emc_pmacro_ob_ddll_long_dqs_rank1_0,
            PMACRO_OB_DDLL_LONG_DQS_RANK1_1 = emc_pmacro_ob_ddll_long_dqs_rank1_1,
            PMACRO_OB_DDLL_LONG_DQS_RANK1_2 = emc_pmacro_ob_ddll_long_dqs_rank1_2,
            PMACRO_OB_DDLL_LONG_DQS_RANK1_3 = emc_pmacro_ob_ddll_long_dqs_rank1_3,
            PMACRO_OB_DDLL_LONG_DQS_RANK1_4 = emc_pmacro_ob_ddll_long_dqs_rank1_4,
            PMACRO_OB_DDLL_LONG_DQS_RANK1_5 = emc_pmacro_ob_ddll_long_dqs_rank1_5,
            PMACRO_IB_DDLL_LONG_DQS_RANK0_0 = emc_pmacro_ib_ddll_long_dqs_rank0_0,
            PMACRO_IB_DDLL_LONG_DQS_RANK0_1 = emc_pmacro_ib_ddll_long_dqs_rank0_1,
            PMACRO_IB_DDLL_LONG_DQS_RANK0_2 = emc_pmacro_ib_ddll_long_dqs_rank0_2,
            PMACRO_IB_DDLL_LONG_DQS_RANK0_3 = emc_pmacro_ib_ddll_long_dqs_rank0_3,
            PMACRO_IB_DDLL_LONG_DQS_RANK1_0 = emc_pmacro_ib_ddll_long_dqs_rank1_0,
            PMACRO_IB_DDLL_LONG_DQS_RANK1_1 = emc_pmacro_ib_ddll_long_dqs_rank1_1,
            PMACRO_IB_DDLL_LONG_DQS_RANK1_2 = emc_pmacro_ib_ddll_long_dqs_rank1_2,
            PMACRO_IB_DDLL_LONG_DQS_RANK1_3 = emc_pmacro_ib_ddll_long_dqs_rank1_3,
            PMACRO_DDLL_LONG_CMD_0 = emc_pmacro_ddll_long_cmd_0,
            PMACRO_DDLL_LONG_CMD_1 = emc_pmacro_ddll_long_cmd_1,
            PMACRO_DDLL_LONG_CMD_2 = emc_pmacro_ddll_long_cmd_2,
            PMACRO_DDLL_LONG_CMD_3 = emc_pmacro_ddll_long_cmd_3,
            PMACRO_DDLL_LONG_CMD_4 = emc_pmacro_ddll_long_cmd_4,
            PMACRO_DDLL_SHORT_CMD_0 = emc_pmacro_ddll_short_cmd_0,
            PMACRO_DDLL_SHORT_CMD_1 = emc_pmacro_ddll_short_cmd_1,
            PMACRO_DDLL_SHORT_CMD_2 = emc_pmacro_ddll_short_cmd_2,
        );

        match self.params {
            SdramParams::Erista(params) => {
                let value = (params.emc_pmacro_common_pad_tx_ctrl | !1) & 0xF;
                emc.write(emc::PMACRO_COMMON_PAD_TX_CTRL, value);
                self.write_spare(params.emc_bct_spare4, params.emc_bct_spare5);
            }
            SdramParams::Mariko(params) => {
                let offset = params.emc_pmacro_ddll_periodic_offset;
                emc.write(emc::PMACRO_DDLL_PERIODIC_OFFSET, offset);
                self.write_spare(params.emc_bct_spare4, params.emc_bct_spare5);
                self.write_spare(params.emc_bct_spare_secure6, params.emc_bct_spare_secure7);
                self.write_spare(params.emc_bct_spare_secure8, params.emc_bct_spare_secure9);
                self.write_spare(params.emc_bct_spare_secure10, params.emc_bct_spare_secure11);
            }
        }
        self.update_timing();
    }

    /// Does for Mariko what is a part of the clock setup on Erista.
    fn program_pad_supplies(&self, params: &MarikoSdramParams) {
        let clk_rst = self.hardware.clk_rst();
        let emc = self.hardware.emc();
        copy_from!(params: emc;
            PMACRO_VTTGEN_CTRL_0 = emc_pmacro_vttgen_ctrl0,
            PMACRO_VTTGEN_CTRL_1 = emc_pmacro_vttgen_ctrl1,
            PMACRO_VTTGEN_CTRL_2 = emc_pmacro_vttgen_ctrl2,
            PMACRO_BG_BIAS_CTRL_0 = emc_pmacro_bg_bias_ctrl0,
        );
        self.write_spare(params.emc_bct_spare_secure0, params.emc_bct_spare_secure1);
        self.write_spare(params.emc_bct_spare_secure2, params.emc_bct_spare_secure3);
        self.write_spare(params.emc_bct_spare_secure4, params.emc_bct_spare_secure5);
        self.update_timing();
        self.wait(params.pmc_vddp_sel_wait + 2);

        clk_rst.write(clkrst::CLK_SOURCE_EMC, params.emc_clock_source);
        clk_rst.write(clkrst::CLK_SOURCE_EMC_DLL, params.emc_clock_source_dll);

        self.select_write_mux(params.emc_dbg, params.emc_dbg_write_mux);
        self.write_spare(params.emc_bct_spare2, params.emc_bct_spare3);
    }

    /// Programs the protected areas, the geometry of the memory and the arbiter.
    fn program_memory_controller(&self) {
        copy!(self.mc:
            VIDEO_PROTECT_BOM = mc_video_protect_bom,
            VIDEO_PROTECT_BOM_ADR_HI = mc_video_protect_bom_adr_hi,
            VIDEO_PROTECT_SIZE_MB = mc_video_protect_size_mb,
            VIDEO_PROTECT_VPR_OVERRIDE = mc_video_protect_vpr_override,
            VIDEO_PROTECT_VPR_OVERRIDE1 = mc_video_protect_vpr_override1,
            VIDEO_PROTECT_GPU_OVERRIDE_0 = mc_video_protect_gpu_override0,
            VIDEO_PROTECT_GPU_OVERRIDE_1 = mc_video_protect_gpu_override1,
            EMEM_ADR_CFG = mc_emem_adr_cfg,
            EMEM_ADR_CFG_DEV0 = mc_emem_adr_cfg_dev0,
            EMEM_ADR_CFG_DEV1 = mc_emem_adr_cfg_dev1,
            EMEM_ADR_CFG_CHANNEL_MASK = mc_emem_adr_cfg_channel_mask,
            EMEM_ADR_CFG_BANK_MASK_0 = mc_emem_adr_cfg_bank_mask0,
            EMEM_ADR_CFG_BANK_MASK_1 = mc_emem_adr_cfg_bank_mask1,
            EMEM_ADR_CFG_BANK_MASK_2 = mc_emem_adr_cfg_bank_mask2,
            EMEM_CFG = mc_emem_cfg,
            SEC_CARVEOUT_BOM = mc_sec_carveout_bom,
            SEC_CARVEOUT_ADR_HI = mc_sec_carveout_adr_hi,
            SEC_CARVEOUT_SIZE_MB = mc_sec_carveout_size_mb,
            MTS_CARVEOUT_BOM = mc_mts_carveout_bom,
            MTS_CARVEOUT_ADR_HI = mc_mts_carveout_adr_hi,
            MTS_CARVEOUT_SIZE_MB = mc_mts_carveout_size_mb,
            EMEM_ARB_CFG = mc_emem_arb_cfg,
            EMEM_ARB_OUTSTANDING_REQ = mc_emem_arb_outstanding_req,
            EMEM_ARB_REFPB_HP_CTRL = mc_emem_arb_refpb_hp_ctrl,
            EMEM_ARB_REFPB_BANK_CTRL = mc_emem_arb_refpb_bank_ctrl,
            EMEM_ARB_TIMING_RCD = mc_emem_arb_timing_rcd,
            EMEM_ARB_TIMING_RP = mc_emem_arb_timing_rp,
            EMEM_ARB_TIMING_RC = mc_emem_arb_timing_rc,
            EMEM_ARB_TIMING_RAS = mc_emem_arb_timing_ras,
            EMEM_ARB_TIMING_FAW = mc_emem_arb_timing_faw,
            EMEM_ARB_TIMING_RRD = mc_emem_arb_timing_rrd,
            EMEM_ARB_TIMING_RAP2PRE = mc_emem_arb_timing_rap2_pre,
            EMEM_ARB_TIMING_WAP2PRE = mc_emem_arb_timing_wap2_pre,
            EMEM_ARB_TIMING_R2R = mc_emem_arb_timing_r2_r,
            EMEM_ARB_TIMING_W2W = mc_emem_arb_timing_w2_w,
            EMEM_ARB_TIMING_CCDMW = mc_emem_arb_timing_ccdmw,
            EMEM_ARB_TIMING_R2W = mc_emem_arb_timing_r2_w,
            EMEM_ARB_TIMING_W2R = mc_emem_arb_timing_w2_r,
            EMEM_ARB_TIMING_RFCPB = mc_emem_arb_timing_rfcpb,
            EMEM_ARB_DA_TURNS = mc_emem_arb_da_turns,
            EMEM_ARB_DA_COVERS = mc_emem_arb_da_covers,
            EMEM_ARB_MISC0 = mc_emem_arb_misc0,
            EMEM_ARB_MISC1 = mc_emem_arb_misc1,
            EMEM_ARB_MISC2 = mc_emem_arb_misc2,
            EMEM_ARB_RING1_THROTTLE = mc_emem_arb_ring1_throttle,
            EMEM_ARB_OVERRIDE = mc_emem_arb_override,
            EMEM_ARB_OVERRIDE_1 = mc_emem_arb_override1,
            EMEM_ARB_RSV = mc_emem_arb_rsv,
            DA_CONFIG0 = mc_da_cfg0,
        );
        self.hardware.mc().write(mc::TIMING_CONTROL, 1);
        copy!(self.mc:
            CLKEN_OVERRIDE = mc_clken_override,
            STAT_CONTROL = mc_stat_control,
        );
    }

    fn program_timings(&self) {
        let emc = self.hardware.emc();
        copy!(self.emc:
            ADR_CFG = emc_adr_cfg,
            CLKEN_OVERRIDE = emc_clken_override,
            PMACRO_AUTOCAL_CFG_0 = emc_pmacro_autocal_cfg0,
            PMACRO_AUTOCAL_CFG_1 = emc_pmacro_autocal_cfg1,
            PMACRO_AUTOCAL_CFG_2 = emc_pmacro_autocal_cfg2,
            AUTO_CAL_VREF_SEL_0 = emc_auto_cal_vref_sel0,
            AUTO_CAL_VREF_SEL_1 = emc_auto_cal_vref_sel1,
            AUTO_CAL_INTERVAL = emc_auto_cal_interval,
            AUTO_CAL_CONFIG = emc_auto_cal_config,
        );
        self.wait(param!(self.emc_auto_cal_wait));
        self.write_spare(param!(self.emc_bct_spare8), param!(self.emc_bct_spare9));
        if let SdramParams::Mariko(params) = self.params {
            emc.write(emc::AUTO_CAL_CONFIG9, params.emc_auto_cal_config9);
        }

        copy!(self.emc:
            CFG_2 = emc_cfg2,
            CFG_PIPE = emc_cfg_pipe,
            CFG_PIPE_1 = emc_cfg_pipe1,
            CFG_PIPE_2 = emc_cfg_pipe2,
            CMDQ = emc_cmd_q,
            MC2EMCQ = emc_mc2_emc_q,
            MRS_WAIT_CNT = emc_mrs_wait_cnt,
            MRS_WAIT_CNT2 = emc_mrs_wait_cnt2,
            FBIO_CFG5 = emc_fbio_cfg5,
            RC = emc_rc,
            RFC = emc_rfc,
            RFCPB = emc_rfc_pb,
            REFCTRL2 = emc_refctrl2,
            RFC_SLR = emc_rfc_slr,
            RAS = emc_ras,
            RP = emc_rp,
            TPPD = emc_tppd,
        );
        if let SdramParams::Mariko(params) = self.params {
            copy_from!(params: emc;
                TRTM = emc_trtm,
                TWTM = emc_twtm,
                TRATM = emc_tratm,
                TWATM = emc_twatm,
                TR2REF = emc_tr2ref,
            );
        }
        copy!(self.emc:
            R2R = emc_r2r,
            W2W = emc_w2w,
            R2W = emc_r2w,
            W2R = emc_w2r,
            R2P = emc_r2p,
            W2P = emc_w2p,
            CCDMW = emc_ccdmw,
            RD_RCD = emc_rd_rcd,
            WR_RCD = emc_wr_rcd,
            RRD = emc_rrd,
            REXT = emc_rext,
            WEXT = emc_wext,
            WDV = emc_wdv,
            WDV_CHK = emc_wdv_chk,
            WSV = emc_wsv,
            WEV = emc_wev,
            WDV_MASK = emc_wdv_mask,
            WS_DURATION = emc_ws_duration,
            WE_DURATION = emc_we_duration,
            QUSE = emc_q_use,
            QUSE_WIDTH = emc_quse_width,
            IBDLY = emc_ibdly,
            OBDLY = emc_obdly,
            EINPUT = emc_e_input,
            EINPUT_DURATION = emc_e_input_duration,
            PUTERM_EXTRA = emc_puterm_extra,
            PUTERM_WIDTH = emc_puterm_width,
        );
        if let SdramParams::Erista(params) = self.params {
            let value = params.emc_pmacro_common_pad_tx_ctrl;
            emc.write(emc::PMACRO_COMMON_PAD_TX_CTRL, value);
        }
        copy!(self.emc:
            DBG = emc_dbg,
            QRST = emc_q_rst,
        );
        emc.write(emc::ISSUE_QRST, 1);
        emc.write(emc::ISSUE_QRST, 0);
        copy!(self.emc:
            QSAFE = emc_q_safe,
            RDV = emc_rdv,
            RDV_MASK = emc_rdv_mask,
            RDV_EARLY = emc_rdv_early,
            RDV_EARLY_MASK = emc_rdv_early_mask,
            QPOP = emc_qpop,
            REFRESH = emc_refresh,
            BURST_REFRESH_NUM = emc_burst_refresh_num,
            PRE_REFRESH_REQ_CNT = emc_pre_refresh_req_cnt,
            PDEX2WR = emc_pd_ex2_wr,
            PDEX2RD = emc_pd_ex2_rd,
            PCHG2PDEN = emc_p_chg2_pden,
            ACT2PDEN = emc_act2_pden,
            AR2PDEN = emc_ar2_pden,
            RW2PDEN = emc_rw2_pden,
            CKE2PDEN = emc_cke2_pden,
            PDEX2CKE = emc_pdex2_cke,
            PDEX2MRR = emc_pdex2_mrr,
            TXSR = emc_txsr,
            TXSRDLL = emc_txsr_dll,
            TCKE = emc_tcke,
            TCKESR = emc_tckesr,
            TPD = emc_tpd,
            TFAW = emc_tfaw,
            TRPAB = emc_trpab,
            TCLKSTABLE = emc_t_clk_stable,
            TCLKSTOP = emc_t_clk_stop,
            TREFBW = emc_t_ref_bw,
            ODT_WRITE = emc_odt_write,
            CFG_DIG_DLL = emc_cfg_dig_dll,
            CFG_DIG_DLL_PERIOD = emc_cfg_dig_dll_period,
        );

        // Without the bit that locks the swizzle registers, which comes later.
        emc.write(
            emc::FBIO_SPARE,
            param!(self.emc_fbio_spare) & !FBIO_SPARE_LOCK,
        );
        copy!(self.emc:
            CFG_RSV = emc_cfg_rsv,
            PMC_SCRATCH1 = emc_pmc_scratch1,
            PMC_SCRATCH2 = emc_pmc_scratch2,
            PMC_SCRATCH3 = emc_pmc_scratch3,
            ACPD_CONTROL = emc_acpd_control,
            TXDSRVTTGEN = emc_txdsrvttgen,
        );
        if let SdramParams::Mariko(params) = self.params {
            let value = params.emc_pmacro_dsr_vttgen_ctrl0;
            emc.write(emc::PMACRO_DSR_VTTGEN_CTRL_0, value);
        }

        // Bypass the pipeline before the first command. Upstream multiplies
        // here, although 0xE looks like a mask.
        let cfg = param!(self.emc_cfg).wrapping_mul(0xE);
        emc.write(emc::CFG, cfg | 0x03C0_0000);
        self.apply_boot_rom_patch();
    }

    fn apply_boot_rom_patch(&self) {
        let mc = self.hardware.mc();
        match self.params {
            SdramParams::Erista(params) => {
                let control = params.boot_rom_patch_control;
                if control & 0x8000_0000 != 0 {
                    let address = 0x7000_0000 + ((control & 0x3FFF_FFFF) << 2);
                    self.write_spare(address, params.boot_rom_patch_data);
                    mc.write(mc::TIMING_CONTROL, 1);
                }
            }
            SdramParams::Mariko(params) => {
                if params.boot_rom_patch_control != 0 {
                    self.write_spare(params.boot_rom_patch_control, params.boot_rom_patch_data);
                    mc.write(mc::TIMING_CONTROL, 1);
                }
                self.write_spare(params.emc_bct_spare_secure12, params.emc_bct_spare_secure13);
                self.write_spare(params.emc_bct_spare_secure14, params.emc_bct_spare_secure15);
                self.write_spare(params.emc_bct_spare_secure16, params.emc_bct_spare_secure17);
            }
        }
    }

    /// Takes the memory through its own start sequence.
    fn start_memory(&self) {
        let pmc = self.hardware.pmc();
        let emc = self.hardware.emc();

        let dpd3 = param!(self.emc_pmc_scratch1) & 0x3FFF_FFFF | 0x4000_0000;
        pmc.write(pmc::IO_DPD3_REQ, dpd3 & 0xCFFF_0000);
        self.wait(param!(self.pmc_io_dpd3_req_wait));

        match self.params {
            SdramParams::Erista(params) => {
                if params.emc_auto_cal_interval == 0 {
                    emc.write(emc::AUTO_CAL_CONFIG, params.emc_auto_cal_config | 0x200);
                }
                emc.write(
                    emc::PMACRO_BRICK_CTRL_RFU2,
                    params.emc_pmacro_brick_ctrl_rfu2,
                );
            }
            SdramParams::Mariko(params) => {
                emc.write(
                    emc::PMACRO_CMD_PAD_TX_CTRL,
                    params.emc_pmacro_cmd_pad_tx_ctrl,
                );
            }
        }

        let calibrate = param!(self.emc_zcal_warm_cold_boot_enables) & 1 != 0;
        if calibrate {
            if self.is_memory(MemoryType::DDR3) {
                emc.write(emc::ZCAL_WAIT_CNT, param!(self.emc_zcal_wait_cnt) << 3);
            } else if self.is_memory(MemoryType::LPDDR4) {
                copy!(self.emc:
                    ZCAL_WAIT_CNT = emc_zcal_wait_cnt,
                    ZCAL_MRW_CMD = emc_zcal_mrw_cmd,
                );
            }
        }
        self.update_timing();
        self.wait(param!(self.emc_timing_control_wait));

        // Let go of the clock enable signal.
        let held = match self.params {
            SdramParams::Erista(_) => !0xFFF8_007F,
            SdramParams::Mariko(_) => !0xFF78_007F,
        };
        pmc.clear_bits(pmc::DDR_CNTRL, held);
        self.wait(param!(self.pmc_ddr_cntrl_wait));

        let gpio = param!(self.emc_pin_gpio_en) << 16 | param!(self.emc_pin_gpio) << 12;
        let extra_wait = param!(self.emc_pin_extra_wait);
        let is_ddr3 = self.is_memory(MemoryType::DDR3);
        if is_ddr3 || self.is_memory(MemoryType::LPDDR4) {
            self.set_pins(gpio);
            self.wait(200 + extra_wait);
            self.set_pins(gpio | 0x100);
            self.wait(if is_ddr3 { 500 } else { 2000 } + extra_wait);
        }
        self.set_pins(gpio | 0x101);
        self.wait(param!(self.emc_pin_program_wait));

        if !self.is_memory(MemoryType::LPDDR4) {
            emc.write(emc::NOP, param!(self.emc_dev_select) << 30 | 1);
        }
        if !self.is_memory(MemoryType::LPDDR2) {
            self.wait(200 + extra_wait);
        }
        if self.is_memory(MemoryType::LPDDR4) {
            self.write_spare(param!(self.emc_bct_spare10), param!(self.emc_bct_spare11));
            copy!(self.emc:
                MRW2 = emc_mrw2,
                MRW = emc_mrw1,
                MRW3 = emc_mrw3,
                MRW4 = emc_mrw4,
                MRW6 = emc_mrw6,
                MRW14 = emc_mrw14,
                MRW8 = emc_mrw8,
                MRW12 = emc_mrw12,
                MRW9 = emc_mrw9,
                MRW13 = emc_mrw13,
            );
            if calibrate {
                self.calibrate(param!(self.emc_zcal_init_dev0));
                if param!(self.emc_dev_select) & 2 == 0 {
                    self.calibrate(param!(self.emc_zcal_init_dev1));
                }
            }
        }
    }

    fn set_pins(&self, value: u32) {
        let emc = self.hardware.emc();
        emc.write(emc::PIN, value);
        // Makes sure that the write has arrived before the wait starts.
        emc.read(emc::PIN);
    }

    /// Calibrates the impedance of one device and latches the result.
    fn calibrate(&self, command: u32) {
        let emc = self.hardware.emc();
        emc.write(emc::ZQ_CAL, command);
        self.wait(param!(self.emc_zcal_init_wait));
        emc.write(emc::ZQ_CAL, command ^ 3);
    }

    /// Starts the periodic work and locks the protected areas.
    fn start_refresh(&self) {
        let emc = self.hardware.emc();
        let mc = self.hardware.mc();
        if let SdramParams::Mariko(params) = self.params {
            self.write_spare(params.emc_bct_spare_secure18, params.emc_bct_spare_secure19);
            self.write_spare(params.emc_bct_spare_secure20, params.emc_bct_spare_secure21);
            self.write_spare(params.emc_bct_spare_secure22, params.emc_bct_spare_secure23);
        }
        copy!(self.pmc: DDR_CFG = pmc_ddr_cfg);

        if !self.is_memory(MemoryType::NONE) {
            copy!(self.emc:
                ZCAL_INTERVAL = emc_zcal_interval,
                ZCAL_WAIT_CNT = emc_zcal_wait_cnt,
                ZCAL_MRW_CMD = emc_zcal_mrw_cmd,
            );
        }
        self.write_spare(param!(self.emc_bct_spare12), param!(self.emc_bct_spare13));
        self.update_timing();

        let devices = param!(self.emc_dev_select);
        let refreshes = param!(self.emc_extra_refresh_num);
        if refreshes != 0 {
            let count = (1 << refreshes) - 1;
            emc.write(emc::REF, devices << 30 | count << 8 | 3);
        }
        emc.write(emc::REFCTRL, devices | 0x8000_0000);

        copy!(self.emc: DYN_SELF_REF_CONTROL = emc_dyn_self_ref_control);
        if let SdramParams::Erista(params) = self.params {
            emc.write(emc::CFG_UPDATE, params.emc_cfg_update);
        }
        copy!(self.emc:
            CFG = emc_cfg,
            FDPD_CTRL_DQ = emc_fdpd_ctrl_dq,
            FDPD_CTRL_CMD = emc_fdpd_ctrl_cmd,
            SEL_DPD_CTRL = emc_sel_dpd_ctrl,
        );
        emc.write(
            emc::FBIO_SPARE,
            param!(self.emc_fbio_spare) | FBIO_SPARE_LOCK,
        );
        self.update_timing();
        if let SdramParams::Mariko(params) = self.params {
            emc.write(emc::CFG_UPDATE, params.emc_cfg_update);
        }
        copy!(self.emc:
            CFG_PIPE_CLK = emc_cfg_pipe_clk,
            FDPD_CTRL_CMD_NO_RAMP = emc_fdpd_ctrl_cmd_no_ramp,
        );

        // The order of the last steps depends on the SoC.
        match self.params {
            SdramParams::Erista(params) => {
                self.set_memory_ready(params.ahb_arbitration_xbar_ctrl_mem_init_done);
                self.lock_carveouts();
            }
            SdramParams::Mariko(params) => {
                let check = params.mc_untranslated_region_check;
                mc.write(mc::UNTRANSLATED_REGION_CHECK, check);
                self.lock_carveouts();
                self.set_memory_ready(params.ahb_arbitration_xbar_ctrl_mem_init_done);
            }
        }
    }

    fn lock_carveouts(&self) {
        copy!(self.mc:
            VIDEO_PROTECT_REG_CTRL = mc_video_protect_write_access,
            SEC_CARVEOUT_REG_CTRL = mc_sec_carveout_protect_write_access,
            MTS_CARVEOUT_REG_CTRL = mc_mts_carveout_reg_ctrl,
        );
        self.hardware.mc().write(mc::EMEM_CFG_ACCESS_CTRL, 1);
    }

    fn set_memory_ready(&self, ready: u32) {
        let done = ARBITRATION_XBAR_CTRL_MEM_INIT_DONE.raw_value(ready);
        self.hardware.ahb_arbc().modify(ARBITRATION_XBAR_CTRL, done);
    }
}

const PLL_M_TIMEOUT_US: u32 = 300;

const FBIO_SPARE_LOCK: u32 = 1 << 1;

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec::Vec;

    use ams_exo_mock::{Block, Bus, Clock, Event};
    use ams_exo_soc::fuse::DramId;
    use ams_tegra::ahb_arbc::AhbArbc;
    use ams_util::Timer;

    use super::*;

    struct Hardware {
        bus: Bus,
        clock: Clock,
        clk_rst: Block<ClkRst>,
        pmc: Block<Pmc>,
        apb_misc: Block<ApbMisc>,
        ahb_arbc: Block<AhbArbc>,
        mc: Block<Mc>,
        emc: Block<Emc>,
    }

    impl Hardware {
        fn new() -> Self {
            let bus = Bus::new();
            let hardware = Self {
                clock: bus.timer(),
                clk_rst: bus.block("clk_rst"),
                pmc: bus.block("pmc"),
                apb_misc: bus.block("apb_misc"),
                ahb_arbc: bus.block("ahb_arbc"),
                mc: bus.block("mc"),
                emc: bus.block("emc"),
                bus,
            };
            // Something to keep in the registers that are changed in part.
            for offset in (0..<Pmc as ams_reg::Block>::SIZE).step_by(4) {
                let value = (0x7000_E400 + offset as u32).wrapping_mul(0x9E37_79B1);
                hardware.pmc.preset(Register::<Pmc>::new(offset), value);
            }
            hardware
        }
    }

    impl Timer for Hardware {
        fn now_us(&self) -> u32 {
            self.clock.now_us()
        }

        fn wait_us(&self, us: u32) {
            self.clock.wait_us(us);
        }
    }

    impl SdramHardware for Hardware {
        fn clk_rst(&self) -> &impl Registers<ClkRst> {
            &self.clk_rst
        }

        fn pmc(&self) -> &impl Registers<Pmc> {
            &self.pmc
        }

        fn apb_misc(&self) -> &impl Registers<ApbMisc> {
            &self.apb_misc
        }

        fn ahb_arbc(&self) -> &impl Registers<AhbArbc> {
            &self.ahb_arbc
        }

        fn mc(&self) -> &impl Registers<Mc> {
            &self.mc
        }

        fn emc(&self) -> &impl Registers<Emc> {
            &self.emc
        }

        fn enable_vdd_memory(&self, soc_type: SocType) {
            self.bus.mark(if soc_type == SocType::Erista {
                "supply of Erista"
            } else {
                "supply of Mariko"
            });
        }
    }

    /// Hashes all writes with their addresses and all waits, so that one number
    /// covers the whole sequence.
    fn fingerprint(events: &[Event]) -> u64 {
        let words = events.iter().flat_map(|event| match *event {
            Event::Write(name, offset, value) => {
                let base = match name {
                    "clk_rst" => 0x6000_6000,
                    "pmc" => 0x7000_E400,
                    "apb_misc" => 0x7000_0000,
                    "ahb_arbc" => 0x6000_C000,
                    "mc" => 0x7001_9000,
                    "emc" => 0x7001_B000,
                    _ => unreachable!(),
                };
                [base + offset as u32, value]
            }
            Event::Wait(us) => [0, us],
            Event::Mark(name) => [3, u32::from(name == "supply of Mariko")],
        });
        words
            .flat_map(u32::to_le_bytes)
            .fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3)
            })
    }

    /// The numbers come from a build of upstream's code for a computer.
    #[test]
    fn does_what_upstream_does() {
        #[rustfmt::skip]
        let memories: [(SocType, &[u32], usize, u64); _] = [
            (SocType::Erista, &[0, 2], 668, 0xB075_F2DF_FF1C_A03B),
            (SocType::Erista, &[1], 668, 0xBB49_0BCA_B2B4_E543),
            (SocType::Erista, &[3], 668, 0x1A7C_D748_8C1C_F1A7),
            (SocType::Erista, &[4], 668, 0x873D_B5DC_138C_170F),
            (SocType::Erista, &[5], 668, 0x8A0C_17A5_BEE6_8737),
            (SocType::Erista, &[6], 668, 0xF2FB_708D_DC27_8D56),
            (SocType::Mariko, &[3, 5, 6], 689, 0x8AEF_2A31_F81C_5D25),
            (SocType::Mariko, &[8, 10, 12, 14], 689, 0x88A9_BB07_F5A1_C9F4),
            (SocType::Mariko, &[9, 13], 692, 0xC410_DE4C_A6A9_21DD),
            (SocType::Mariko, &[11, 15], 689, 0x3F35_99C1_9A3D_DC5D),
            (SocType::Mariko, &[17, 19, 24], 689, 0xA31E_9012_B07C_D2D9),
            (SocType::Mariko, &[18, 23, 28], 692, 0x1C6D_F227_733F_3CC0),
            (SocType::Mariko, &[20, 21, 22], 689, 0xB185_7775_587E_D2DC),
            (SocType::Mariko, &[25, 26, 27], 689, 0x467A_53D4_C572_B0C0),
            (SocType::Mariko, &[29, 30, 31], 689, 0x4E01_E9FA_7DE0_6397),
            (SocType::Mariko, &[32, 33, 34], 689, 0xDFBE_FA3E_E4B3_C804),
        ];
        for (soc_type, ids, count, expected) in memories {
            for &id in ids {
                let hardware = Hardware::new();
                let locked = |value| value | 1 << 27;
                hardware.clk_rst.on_write(clkrst::PLLM_BASE, locked);
                let mut params = SdramParams::new(soc_type, DramId(id)).unwrap();
                initialize(&hardware, &mut params);

                // Upstream's lock is not a part of the numbers.
                let events = hardware.bus.take();
                let (events, lock) = events.split_at(count);
                assert_eq!(fingerprint(events), expected, "{soc_type:?} {id}");
                assert!(!lock.is_empty());
                assert!(lock.iter().all(|e| matches!(e, Event::Write("pmc", ..))));
            }
        }
    }

    #[test]
    fn goes_on_without_a_lock_of_the_clock() {
        let hardware = Hardware::new();
        let params = SdramParams::new(SocType::Erista, DramId(0)).unwrap();
        let SdramParams::Erista(erista) = &params else {
            unreachable!()
        };
        let setup = Setup {
            hardware: &hardware,
            params: &params,
        };
        setup.start_pll_m(erista);
        assert!(hardware.now_us() >= PLL_M_TIMEOUT_US);
        let events = hardware.bus.take();
        assert!(!events.contains(&Event::Wait(10)));
    }

    #[test]
    #[should_panic(expected = "unexpected register 0x40000000")]
    fn refuses_registers_of_other_devices() {
        let hardware = Hardware::new();
        let params = SdramParams::new(SocType::Mariko, DramId(8)).unwrap();
        let setup = Setup {
            hardware: &hardware,
            params: &params,
        };
        setup.write_spare(0, 1);
        assert_eq!(hardware.bus.take(), Vec::new());
        setup.write_spare(0x4000_0000, 1);
    }
}
