// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! One I2C controller.
//!
//! Upstream's names have a `I2C_` prefix.

use ams_reg::{fields, registers, values};

use crate::{Flag, Switch};

registers! {
    /// One I2C controller.
    pub block I2c: 0x100;

    I2C_CNFG = 0x000;
    I2C_CMD_ADDR0 = 0x004;
    I2C_CMD_DATA1 = 0x00C;
    I2C_STATUS = 0x01C;
    TX_PACKET_FIFO = 0x050;
    RX_FIFO = 0x054;
    PACKET_TRANSFER_STATUS = 0x058;
    FIFO_CONTROL = 0x05C;
    FIFO_STATUS = 0x060;
    INTERRUPT_MASK_REGISTER = 0x064;
    INTERRUPT_STATUS_REGISTER = 0x068;
    CLK_DIVISOR_REGISTER = 0x06C;
    BUS_CLEAR_CONFIG = 0x084;
    BUS_CLEAR_STATUS = 0x088;
    CONFIG_LOAD = 0x08C;
    INTERFACE_TIMING_0 = 0x094;
    INTERFACE_TIMING_1 = 0x098;
    HS_INTERFACE_TIMING_0 = 0x094;
    HS_INTERFACE_TIMING_1 = 0x098;
    /// Where the driver of the system modules has `HS_INTERFACE_TIMING_0`.
    #[doc(alias = "hs_interface_timing_0")]
    HIGH_SPEED_TIMING_0 = 0x09C;
    #[doc(alias = "hs_interface_timing_1")]
    HIGH_SPEED_TIMING_1 = 0x0A0;
}

fields! {
    I2c:

    I2C_CNFG_LENGTH = 1, 3;
    I2C_CNFG_CMD1: Direction = 6;
    I2C_CNFG_SEND: Start = 9;
    I2C_CNFG_PACKET_MODE_EN: Start = 10;
    I2C_CNFG_NEW_MASTER_FSM: Switch = 11;
    I2C_CNFG_DEBOUNCE_CNT: I2cCnfgDebounceCnt = 12;

    I2C_CMD_ADDR0_7BIT_RW: Direction = 0;
    I2C_CMD_ADDR0_7BIT_ADDR = 1, 7;

    I2C_STATUS_CMD1_STAT: I2cStatusCmd1Stat = 0;
    I2C_STATUS_CMD2_STAT: I2cStatusCmd2Stat = 4;
    I2C_STATUS_BUSY: I2cStatusBusy = 8;

    PACKET_TRANSFER_STATUS_CONTROLLER_BUSY: Flag = 0;
    PACKET_TRANSFER_STATUS_ARB_LOST: Flag = 1;
    PACKET_TRANSFER_STATUS_NOACK_FOR_DATA: Flag = 2;
    PACKET_TRANSFER_STATUS_NOACK_FOR_ADDR: Flag = 3;

    FIFO_CONTROL_RX_FIFO_FLUSH: Flag = 0;
    FIFO_CONTROL_TX_FIFO_FLUSH: Flag = 1;

    FIFO_CONTROL_FIFO_FLUSH: FifoControlFifoFlush = 0;

    FIFO_CONTROL_RX_FIFO_TRIG = 2, 3;
    FIFO_CONTROL_TX_FIFO_TRIG = 5, 3;

    FIFO_STATUS_RX_FIFO_FULL_CNT = 0, 4;
    FIFO_STATUS_TX_FIFO_EMPTY_CNT = 4, 4;

    INTERRUPT_MASK_REGISTER_RFIFO_DATA_REQ_INT_EN: Switch = 0;
    INTERRUPT_MASK_REGISTER_TFIFO_DATA_REQ_INT_EN: Switch = 1;
    INTERRUPT_MASK_REGISTER_ARB_LOST_INT_EN: Switch = 2;
    INTERRUPT_MASK_REGISTER_NOACK_INT_EN: Switch = 3;
    INTERRUPT_MASK_REGISTER_RFIFO_UNF_INT_EN: Switch = 4;
    INTERRUPT_MASK_REGISTER_TFIFO_OVF_INT_EN: Switch = 5;
    INTERRUPT_MASK_REGISTER_ALL_PACKETS_XFER_COMPLETE_INT_EN: Switch = 6;
    INTERRUPT_MASK_REGISTER_PACKET_XFER_COMPLETE_INT_EN: Switch = 7;

    INTERRUPT_STATUS_REGISTER_RFIFO_DATA_REQ: Flag = 0;
    INTERRUPT_STATUS_REGISTER_TFIFO_DATA_REQ: Flag = 1;
    INTERRUPT_STATUS_REGISTER_ARB_LOST: Flag = 2;
    INTERRUPT_STATUS_REGISTER_NOACK: Flag = 3;
    INTERRUPT_STATUS_REGISTER_RFIFO_UNF: Flag = 4;
    INTERRUPT_STATUS_REGISTER_TFIFO_OVF: Flag = 5;
    INTERRUPT_STATUS_REGISTER_ALL_PACKETS_XFER_COMPLETE: Flag = 6;
    INTERRUPT_STATUS_REGISTER_PACKET_XFER_COMPLETE: Flag = 7;

    INTERRUPT_STATUS_REGISTER_BUS_CLEAR_DONE: Flag = 11;

    CLK_DIVISOR_REGISTER_HSMODE = 0, 16;
    CLK_DIVISOR_REGISTER_STD_FAST_MODE = 16, 16;

    BUS_CLEAR_CONFIG_BC_ENABLE: Switch = 0;
    BUS_CLEAR_CONFIG_BC_TERMINATE: BusClearConfigBcTerminate = 1;
    BUS_CLEAR_CONFIG_BC_STOP_COND: BusClearConfigBcStopCond = 2;
    BUS_CLEAR_CONFIG_BC_SCLK_THRESHOLD = 16, 8;

    BUS_CLEAR_STATUS_BC_STATUS: BusClearStatusBcStatus = 0;

    CONFIG_LOAD_MSTR_CONFIG_LOAD: Switch = 0;
    CONFIG_LOAD_SLV_CONFIG_LOAD: Switch = 1;
    CONFIG_LOAD_TIMEOUT_CONFIG_LOAD: Switch = 2;
    CONFIG_LOAD_RESERVED_BIT_5 = 5, 1;

    INTERFACE_TIMING_0_TLOW = 0, 6;
    INTERFACE_TIMING_0_THIGH = 8, 6;

    HS_INTERFACE_TIMING_0_HS_TLOW = 0, 6;
    HS_INTERFACE_TIMING_0_HS_THIGH = 8, 6;

    // The three words before the data of a packet in `TX_PACKET_FIFO`.
    IO_PACKET_HEADER_WORD0_PKT_TYPE: PacketType = 0;
    IO_PACKET_HEADER_WORD0_PROTOCOL: PacketProtocol = 4;
    IO_PACKET_HEADER_WORD0_CONTROLLER_ID = 12, 4;
    IO_PACKET_HEADER_WORD0_PKT_ID = 16, 8;
    IO_PACKET_HEADER_WORD0_PROT_HDR_SZ: ProtocolHeaderSize = 28;

    /// The number of bytes without one.
    IO_PACKET_HEADER_WORD1_PAYLOAD_SIZE = 0, 12;

    IO_PACKET_PROTOCOL_HEADER_SLAVE_ADDR = 0, 10;
    IO_PACKET_PROTOCOL_HEADER_HS_MASTER_ADDR = 12, 3;
    IO_PACKET_PROTOCOL_HEADER_CONTINUE_XFER: ContinueTransfer = 15;
    IO_PACKET_PROTOCOL_HEADER_REPEAT_START_STOP: RepeatStartStop = 16;
    IO_PACKET_PROTOCOL_HEADER_IE: Switch = 17;
    IO_PACKET_PROTOCOL_HEADER_ADDRESS_MODE: AddressMode = 18;
    IO_PACKET_PROTOCOL_HEADER_READ_WRITE: Direction = 19;
    IO_PACKET_PROTOCOL_HEADER_SEND_START_BYTE: Switch = 20;
    IO_PACKET_PROTOCOL_HEADER_CONTINUE_ON_NACK: Switch = 21;
    IO_PACKET_PROTOCOL_HEADER_HS_MODE: Switch = 22;
}

values! {
    pub enum Direction { Write, Read }

    pub enum Start { Nop, Go }

    pub enum I2cCnfgDebounceCnt {
        NoDebounce, Debounce2t, Debounce4t, Debounce6t, Debounce8t, Debounce10t, Debounce12t,
        Debounce14t,
    }

    pub enum I2cStatusCmd1Stat {
        Sl1XferSuccessful, Sl1NoackForByte1, Sl1NoackForByte2, Sl1NoackForByte3, Sl1NoackForByte4,
        Sl1NoackForByte5, Sl1NoackForByte6, Sl1NoackForByte7, Sl1NoackForByte8, Sl1NoackForByte9,
        Sl1NoackForByte10, Reserved11, Reserved12, Reserved13, Reserved14, Reserved15,
    }

    pub enum I2cStatusCmd2Stat {
        Sl2XferSuccessful, Sl2NoackForByte1, Sl2NoackForByte2, Sl2NoackForByte3, Sl2NoackForByte4,
        Sl2NoackForByte5, Sl2NoackForByte6, Sl2NoackForByte7, Sl2NoackForByte8, Sl2NoackForByte9,
        Sl2NoackForByte10, Reserved11, Reserved12, Reserved13, Reserved14, Reserved15,
    }

    pub enum I2cStatusBusy { NotBusy, Busy }

    pub enum FifoControlFifoFlush { RxUnsetTxUnset, RxSetTxUnset, RxUnsetTxSet, RxSetTxSet }

    pub enum BusClearConfigBcTerminate { Threshold, Immediate }

    pub enum BusClearConfigBcStopCond { NoStop, Stop }

    pub enum BusClearStatusBcStatus { NotCleared, Cleared }

    pub enum PacketType { Request, Response, Interrupt, Stop, Rsvd4, Rsvd5, Rsvd6, Rsvd7 }

    pub enum PacketProtocol {
        Rsvd0, I2c, Rsvd2, Rsvd3, Rsvd4, Rsvd5, Rsvd6, Rsvd7, Rsvd8, Rsvd9, Rsvd10, Rsvd11, Rsvd12,
        Rsvd13, Rsvd14, Rsvd15,
    }

    pub enum ProtocolHeaderSize { OneWord, TwoWords, ThreeWords, FourWords }

    pub enum ContinueTransfer { UseRepeatStartStop, Continue }

    pub enum RepeatStartStop { StopCondition, RepeatStartCondition }

    pub enum AddressMode { SevenBit, TenBit }
}
