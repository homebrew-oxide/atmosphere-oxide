// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The commands behind `monitor` in the console of GDB.

use ams_svc_user::{MemoryAttribute, MemoryInfo, MemoryPermission, MemoryState};

use crate::process::{DebugProcess, Region};
use crate::text::{Text, leading_number};

const HELP: &[u8] = b"get info\n\
    get mappings\n\
    get mappings {address}\n\
    get mapping {address}\n\
    wait application\n\
    wait {program id}\n";

/// The room for the last lines of a list of mappings.
const MAPPING_ROOM: usize = 0x90;

/// A command that the user typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command<'a> {
    Help,
    GetInfo,
    /// The mappings from an address on.
    GetMappings(u64),
    /// The mapping at an address.
    GetMapping(u64),
    WaitForApplication,
    /// Waits for a program, given by its ID.
    WaitForProgram(u64),
    Unknown(&'a [u8]),
}

impl<'a> Command<'a> {
    pub fn parse(text: &'a [u8]) -> Self {
        let address = |text: &[u8]| leading_number(text.strip_prefix(b"0x").unwrap_or(text));
        let starts_with_any = |names: &[&str]| {
            let mut names = names.iter();
            names.any(|name| text.starts_with(name.as_bytes()))
        };
        if starts_with_any(&["help"]) {
            Self::Help
        } else if starts_with_any(&["get base", "get info", "get modules"]) {
            Self::GetInfo
        } else if let Some(rest) = text.strip_prefix(b"get mappings") {
            Self::GetMappings(rest.strip_prefix(b" ").map_or(0, address))
        } else if let Some(rest) = text.strip_prefix(b"get mapping ") {
            Self::GetMapping(address(rest))
        } else if starts_with_any(&["wait application", "wait app"]) {
            Self::WaitForApplication
        } else if let Some(rest) = text.strip_prefix(b"wait ") {
            match address(rest) {
                0 => Self::Unknown(text),
                program_id => Self::WaitForProgram(program_id),
            }
        } else {
            Self::Unknown(text)
        }
    }

    /// Runs a command that only looks at the program.
    pub fn run(self, process: &DebugProcess, output: &mut Text<'_>) {
        match self {
            Self::Help => output.push(HELP),
            Self::Unknown(text) => {
                output.push(b"Unknown command `");
                output.push(text);
                output.push(b"`\n");
            }
            _ if !process.is_attached() => output.push(b"Not attached.\n"),
            Self::GetInfo => print_info(process, output),
            Self::GetMappings(start) => print_mappings(process, start, output),
            Self::GetMapping(address) => match process.query_memory(address) {
                Ok(mapping) => print_mapping(&mapping, output),
                Err(_) => output.print(format_args!("{address:#018x}: No mapping.\n")),
            },
            Self::WaitForApplication | Self::WaitForProgram(_) => {}
        }
    }
}

fn print_info(process: &DebugProcess, output: &mut Text<'_>) {
    let description = process.description();
    output.print(format_args!("Process:     {:#x} (", process.process_id()));
    output.push(process.name());
    output.print(format_args!(
        ")\n\
        Program Id:  {:#018x}\n\
        Application: {}\n\
        Hbl:         {}\n\
        Layout:\n",
        description.program_id,
        u8::from(description.is_application),
        u8::from(description.is_homebrew_loader),
    ));
    for (name, region) in [
        ("Alias:", description.alias),
        ("Heap: ", description.heap),
        ("Aslr: ", description.aslr),
        ("Stack:", description.stack),
    ] {
        let (first, last) = (region.address, region.last());
        output.print(format_args!("  {name} {first:#012x} - {last:#012x}\n"));
    }
    output.push(b"Modules:\n");
    for module in process.modules() {
        let region = Region {
            address: module.address,
            size: module.size,
        };
        let (first, last) = (region.address, region.last());
        output.print(format_args!("  {first:#012x} - {last:#012x} "));
        output.push(module.name());
        output.print(format_args!("{}\n", module.extension()));
    }
}

fn print_mappings(process: &DebugProcess, mut address: u64, output: &mut Text<'_>) {
    output.print(format_args!("Mappings (starting from {address:#012x}):\n"));
    loop {
        if output.room() < MAPPING_ROOM {
            output.print(format_args!(
                "<-- Send `monitor get mappings {address:#012x}` to continue -->\n"
            ));
            break;
        }
        let Ok(mapping) = process.query_memory(address) else {
            break;
        };
        let next = mapping.base_address.wrapping_add(mapping.size);
        // The kernel describes everything behind the address space as one last mapping.
        if mapping.state != MemoryState::INACCESSIBLE || next != 0 {
            output.push(b"  ");
            print_mapping(&mapping, output);
        }
        if next <= address {
            break;
        }
        address = next;
    }
}

fn print_mapping(mapping: &MemoryInfo, output: &mut Text<'_>) {
    let region = Region {
        address: mapping.base_address,
        size: mapping.size,
    };
    let (first, last) = (region.address, region.last());
    let permission = match mapping.permission {
        _ if mapping.state == MemoryState::FREE => "   ",
        MemoryPermission::READ_EXECUTE => "r-x",
        MemoryPermission::READ => "r--",
        MemoryPermission::READ_WRITE => "rw-",
        _ => "---",
    };
    let state = state_name(mapping.state);
    output.print(format_args!(
        "{first:#012x} - {last:#012x} {permission} {state:16} "
    ));
    for (attribute, letter) in [
        (MemoryAttribute::LOCKED, b"L"),
        (MemoryAttribute::IPC_LOCKED, b"I"),
        (MemoryAttribute::DEVICE_SHARED, b"D"),
        (MemoryAttribute::UNCACHED, b"U"),
    ] {
        let is_set = mapping.attribute.contains(attribute);
        output.push(if is_set { letter } else { b"-" });
    }
    output.print(format_args!(
        " [{}, {}]\n",
        mapping.ipc_count, mapping.device_count
    ));
}

#[doc(alias = "GetMemoryStateName")]
fn state_name(state: MemoryState) -> &'static str {
    match state {
        MemoryState::FREE => "----- Free -----",
        MemoryState::IO => "Io",
        MemoryState::STATIC => "Static",
        MemoryState::CODE => "Code",
        MemoryState::CODE_DATA => "CodeData",
        MemoryState::NORMAL => "Normal",
        MemoryState::SHARED => "Shared",
        MemoryState::ALIAS => "Alias",
        MemoryState::ALIAS_CODE => "AliasCode",
        MemoryState::ALIAS_CODE_DATA => "AliasCodeData",
        MemoryState::IPC => "Ipc",
        MemoryState::STACK => "Stack",
        MemoryState::THREAD_LOCAL => "ThreadLocal",
        MemoryState::TRANSFERED => "Transfered",
        MemoryState::SHARED_TRANSFERED => "SharedTransfered",
        MemoryState::SHARED_CODE => "SharedCode",
        MemoryState::INACCESSIBLE => "Inaccessible",
        MemoryState::NON_SECURE_IPC => "NonSecureIpc",
        MemoryState::NON_DEVICE_IPC => "NonDeviceIpc",
        MemoryState::KERNEL => "Kernel",
        MemoryState::GENERATED_CODE => "GeneratedCode",
        MemoryState::CODE_OUT => "CodeOut",
        MemoryState::COVERAGE => "Coverage",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_have_arguments() {
        for (text, command) in [
            ("help", Command::Help),
            ("get base", Command::GetInfo),
            ("get modules", Command::GetInfo),
            ("get mappings", Command::GetMappings(0)),
            ("get mappings 0x12ab", Command::GetMappings(0x12AB)),
            ("get mappings 12AB", Command::GetMappings(0x12AB)),
            ("get mapping 0x8000", Command::GetMapping(0x8000)),
            ("wait app", Command::WaitForApplication),
            ("wait application", Command::WaitForApplication),
            (
                "wait 0x010000000000100D",
                Command::WaitForProgram(0x0100_0000_0000_100D),
            ),
            ("wait homebrew", Command::Unknown(b"wait homebrew")),
            ("get", Command::Unknown(b"get")),
        ] {
            assert_eq!(Command::parse(text.as_bytes()), command, "{text}");
        }
    }
}
