// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The commands of the services `lm` and `lm:get`.

use ams_sf::{AutoSelect, ClientProcessId, InBuffer, Object, OutBuffer, Result, interface, values};
use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};

bitflags! {
    /// Where the server sends logs.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct LogDestination: u32 {
        /// To the computer and to the SD card.
        const TARGET_MANAGER = 1 << 0;
        const UART = 1 << 1;
        const UART_IF_SLEEP = 1 << 2;
        const ALL = 0xFFFF;
        const _ = !0;
    }
}

values!(LogDestination);

interface! {
    /// The service `lm`.
    pub trait ILogService(0xE1D7_F748) => LogServiceClient {
        [0] fn open_logger(&self, client: ClientProcessId) -> Result<Object<dyn ILogger>>;
    }
}

interface! {
    /// Takes the logs of one program.
    pub trait ILogger(0x3E81_DAD2) => LoggerClient {
        /// Adds a [`Packet`](crate::Packet) to the log.
        [0] fn log(&self, message: InBuffer<'_, AutoSelect>) -> Result;
        /// Sets the destination for the logs of all programs.
        [1] fn set_destination(&self, destination: LogDestination) -> Result;
    }
}

interface! {
    /// The service `lm:get`, which has a copy of the text of all logs.
    pub trait ILogGetter(0x565E_A15C) => LogGetterClient {
        [0] fn start_logging(&self) -> Result;
        [1] fn stop_logging(&self) -> Result;
        /// Returns the size of the text and how often text was dropped.
        #[doc(alias = "GetLog")]
        [2] fn log(&self, message: OutBuffer<'_, AutoSelect>) -> Result<(i64, u32)>;
    }
}
