// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;

use ams_host_socket::HostConnection;
use ams_ncm_types::open_enums;
use ams_results::cs;
use bytemuck::{Pod, Zeroable};

use crate::Shell;

open_enums! {
    pub struct Command(u32) {
        NONE = 0,
        LAUNCH_PROGRAM_FROM_HOST = 1,
        TERMINATE_PROCESSES = 2,
        GET_FIRMWARE_VERSION = 3,
        REBOOT = 4,
        SET_SAFE_MODE = 5,
        REGISTER_TENV_DEFINITION_FILE_PATH = 6,
        TERMINATE_APPLICATION = 7,
        SHUTDOWN = 8,
        SUBSCRIBE_PROCESS_EVENT = 9,
        GET_TITLE_NAME = 10,
        CONTROL_VIRTUAL_TEMPERATURE = 11,
        LAUNCH_INSTALLED_APPLICATION = 12,
        LAUNCH_GAME_CARD_APPLICATION = 13,
        LAUNCH_INSTALLED_SYSTEM_PROCESS = 14,
        TAKE_SCREEN_SHOT = 15,
        TAKE_FOREGROUND_SCREEN_SHOT = 16,
        SIMULATE_GAME_CARD_DETECTION = 17,
        SIMULATE_SD_CARD_DETECTION = 18,
        DUMP_RUNNING_APPLICATION = 19,
    }

    pub struct Response(u32) {
        NONE = 0,
        SUCCESS = 1,
        ERROR = 2,
        PROGRAM_EXITED = 3,
        FIRMWARE_VERSION = 4,
        JIT_DEBUG = 5,
        PROGRAM_LAUNCHED = 6,
        TITLE_NAME = 7,
        SCREEN_SHOT = 8,
    }
}

/// The start of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct CommandHeader {
    /// A number that all responses to the command have.
    pub id: u64,
    pub command: Command,
    /// The number of bytes after the header.
    pub body_size: u32,
}

const _: () = assert!(size_of::<CommandHeader>() == 0x10);

/// The start of a response.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ResponseHeader {
    pub id: u64,
    pub response: Response,
    /// The number of bytes after the header.
    pub body_size: u32,
}

const _: () = assert!(size_of::<ResponseHeader>() == 0x10);

/// Handles commands. Several connections can have commands at the same time.
pub trait CommandProcessor: Send + Sync {
    /// Handles a command and sends the response. Returns whether the connection stays open.
    fn process_command(
        &self,
        shell: &Shell,
        header: &CommandHeader,
        body: &[u8],
        connection: &Arc<dyn HostConnection>,
    ) -> bool;
}

/// Answers all commands with [`cs::UNKNOWN_COMMAND`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Unsupported;

impl CommandProcessor for Unsupported {
    fn process_command(
        &self,
        shell: &Shell,
        header: &CommandHeader,
        _: &[u8],
        connection: &Arc<dyn HostConnection>,
    ) -> bool {
        shell.send_error(&**connection, header.id, cs::UNKNOWN_COMMAND);
        true
    }
}
