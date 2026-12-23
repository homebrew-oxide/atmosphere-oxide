// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The flow controller.
//!
//! Upstream's names have a `FLOW_CTLR_` prefix.

use ams_reg::{fields, registers, values};

use crate::{State, Switch};

registers! {
    /// The flow controller.
    pub block FlowCtlr: 0x1000;

    RAM_REPAIR = 0x040;
    FLOW_DBG_QUAL = 0x050;
    CC4_HVC_CONTROL = 0x060;
    CC4_RETENTION_CONTROL = 0x064;
    CC4_HVC_RETRY = 0x08C;
    L2FLUSH_CONTROL = 0x094;
    BPMP_CLUSTER_CONTROL = 0x098;

    CPU0_CSR = 0x008;
    CPU1_CSR = 0x018;
    CPU2_CSR = 0x020;
    CPU3_CSR = 0x028;

    HALT_CPU0_EVENTS = 0x000;
    HALT_CPU1_EVENTS = 0x014;
    HALT_CPU2_EVENTS = 0x01C;
    HALT_CPU3_EVENTS = 0x024;
    HALT_COP_EVENTS = 0x004;

    CC4_CORE0_CTRL = 0x06C;
    CC4_CORE1_CTRL = 0x070;
    CC4_CORE2_CTRL = 0x074;
    CC4_CORE3_CTRL = 0x078;
}

fields! {
    FlowCtlr:

    CPUN_CSR_ENABLE: Switch = 0;
    CPUN_CSR_WAIT_WFI_BITMAP = 8, 4;
    CPUN_CSR_ENABLE_EXT: CpunCsrEnableExt = 12;
    CPUN_CSR_EVENT_FLAG: bool = 14;
    CPUN_CSR_INTR_FLAG: bool = 15;

    HALT_CPUN_EVENTS_GIC_FIQN: Switch = 8;
    HALT_CPUN_EVENTS_GIC_IRQN: Switch = 9;
    HALT_CPUN_EVENTS_LIC_FIQN: Switch = 10;
    HALT_CPUN_EVENTS_LIC_IRQN: Switch = 11;

    HALT_CPUN_EVENTS_FLOW_MODE: HaltCpunEventsFlowMode = 29;

    HALT_COP_EVENTS_JTAG: State = 28;
    HALT_COP_EVENTS_MODE: HaltCopEventsMode = 29;

    FLOW_DBG_QUAL_FIQ2CCPLEX_ENABLE: Switch = 28;

    RAM_REPAIR_REQ: Switch = 0;
    RAM_REPAIR_STS: RamRepairSts = 1;

    BPMP_CLUSTER_CONTROL_ACTIVE_CLUSTER: BpmpClusterControlActiveCluster = 0;
    BPMP_CLUSTER_CONTROL_CLUSTER_SWITCH_ENABLE: Switch = 1;
    BPMP_CLUSTER_CONTROL_ACTIVE_CLUSTER_LOCK: Switch = 2;
}

values! {
    pub enum CpunCsrEnableExt {
        PowergateCpuOnly, PowergateBothCpuNoncpu, PowergateCpuTurnoffCpurail, PgEmulation,
    }

    pub enum HaltCpunEventsFlowMode {
        None, RunAndInt, Waitevent, WaiteventAndInt, StopUntilIrq, StopUntilEventAndIrq, Reserved6,
        Reserved7,
    }

    pub enum HaltCopEventsMode {
        FlowModeNone, FlowModeRunAndInt, FlowModeStop, FlowModeStopAndInt, FlowModeStopUntilIrq,
        FlowModeStopUntilIrqAndInt, FlowModeStopUntilEventAndIrq, Reserved7,
    }

    pub enum RamRepairSts { Requested, Done }

    pub enum BpmpClusterControlActiveCluster { Fast, Slow }
}
