// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::format;
use alloc::vec::Vec;

use ams_results::Result;
use ams_ro::ModuleHeader;
use ams_svc_user::{MemoryPermission, MemoryState};
use bytemuck::{Pod, Zeroable};

use crate::process::Process;
use crate::threads::ThreadInfo;
use crate::until_zero;
use crate::writer::ReportWriter;

const MODULE_COUNT_MAX: usize = 0x60;
const NAME_LENGTH_MAX: usize = 0x20;
const MODULE_ID_SIZE: usize = 0x20;
const PAGE_SIZE: usize = 0x1000;

/// The start of the read-only data.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct ModulePath {
    zero: u32,
    length: i32,
    path: [u8; 0x200],
}

/// `Elf64_Sym`
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct ElfSymbol {
    name: u32,
    info: u8,
    other: u8,
    section: u16,
    value: u64,
    size: u64,
}

impl ElfSymbol {
    /// Returns whether this is a function of the module itself.
    fn is_function(&self) -> bool {
        const FUNCTION: u8 = 2;
        const UNDEFINED: u16 = 0;
        const FIRST_RESERVED: u16 = 0xFF00;

        self.section != UNDEFINED && self.section < FIRST_RESERVED && self.info & 0xF == FUNCTION
    }
}

/// Where the names of functions are.
#[derive(Clone, Copy, Debug)]
struct SymbolTable {
    symbols: u64,
    strings: u64,
    count: u32,
}

/// Code of the program.
#[doc(alias = "ModuleInfo")]
#[derive(Clone, Debug)]
pub(crate) struct Module {
    name: [u8; NAME_LENGTH_MAX],
    id: [u8; MODULE_ID_SIZE],
    pub start: u64,
    end: u64,
    symbol_table: Option<SymbolTable>,
}

impl Module {
    fn read(process: &Process, start: u64, end: u64, is_64_bit: bool) -> Self {
        let mut module = Self {
            name: module_name(process, start, end).unwrap_or_default(),
            id: module_id(process, end).unwrap_or_default(),
            start,
            end,
            symbol_table: None,
        };
        if module.name[0] == 0 {
            // Some homebrew has no name.
            let [first, second, third, fourth, ..] = module.id;
            let id = u32::from_be_bytes([first, second, third, fourth]);
            module.name[..10].copy_from_slice(format!("[{id:08x}]").as_bytes());
        } else if is_64_bit {
            module.symbol_table = symbol_table(process, start, end);
        }
        module
    }

    pub fn name(&self) -> &[u8] {
        until_zero(&self.name)
    }

    pub fn contains(&self, address: u64) -> bool {
        (self.start..self.end).contains(&address)
    }

    /// Returns the address and the name of the function at an address.
    pub fn function(&self, process: &Process, address: u64) -> Option<(u64, [u8; 0x80])> {
        let table = self.symbol_table?;
        for index in 0..u64::from(table.count) {
            let offset = index * size_of::<ElfSymbol>() as u64;
            let symbol: ElfSymbol = process.value(table.symbols.wrapping_add(offset)).ok()?;
            let start = self.start.wrapping_add(symbol.value);
            if symbol.is_function() && (start..start.wrapping_add(symbol.size)).contains(&address) {
                let mut name = [0; 0x80];
                let name_address = table.strings.wrapping_add(symbol.name.into());
                process.read(name_address, &mut name).ok()?;
                name[0x7F] = 0;
                return Some((start, name));
            }
        }
        None
    }
}

/// Reads the path of the program on the computer that built it, and returns the name of the file.
#[doc(alias = "GetModuleName")]
fn module_name(process: &Process, text: u64, read_only: u64) -> Option<[u8; NAME_LENGTH_MAX]> {
    let mapping = process.mapping(read_only).ok()?;
    if mapping.permission != MemoryPermission::READ {
        return None;
    }
    let data = mapping.base_address.wrapping_add(mapping.size);
    let start: ModulePath = process.value(read_only).ok()?;

    // Old programs have the distance to their data here instead.
    let data_offset = u64::from(start.zero) | u64::from(start.length as u32) << 32;
    if text.wrapping_add(data_offset) == data || start.zero != 0 || start.length <= 0 {
        return None;
    }

    let length = start.path.len().min(start.length as usize);
    let path = &start.path[..length];
    let file_name = path.rsplit(|byte| matches!(byte, b'/' | b'\\')).next()?;
    let mut name = [0; NAME_LENGTH_MAX];
    let length = file_name.len().min(NAME_LENGTH_MAX - 1);
    name[..length].copy_from_slice(&file_name[..length]);
    Some(name)
}

/// Finds the GNU build ID, which is near the end of the read-only data.
#[doc(alias = "GetModuleId")]
fn module_id(process: &Process, read_only: u64) -> Option<[u8; MODULE_ID_SIZE]> {
    const SIGNATURE: &[u8; 4] = b"GNU\0";

    let mapping = process.mapping(read_only).ok()?;
    if mapping.permission != MemoryPermission::READ {
        return None;
    }
    let pages = match mapping.size >= 2 * PAGE_SIZE as u64 {
        true => 2,
        false => 1,
    };
    let mut end = alloc::vec![0; pages * PAGE_SIZE];
    let address = mapping.base_address + mapping.size - end.len() as u64;
    process.read(address, &mut end).ok()?;
    let mut notes = end.windows(SIGNATURE.len() + MODULE_ID_SIZE);
    let note = notes.rfind(|note| note.starts_with(SIGNATURE))?;
    note[SIGNATURE.len()..].try_into().ok()
}

/// Finds the symbol table through the `.dynamic` section.
#[doc(alias = "DetectModuleSymbolTable")]
fn symbol_table(process: &Process, text: u64, read_only: u64) -> Option<SymbolTable> {
    const END: u64 = 0;
    const HASH: u64 = 4;
    const STRINGS: u64 = 5;
    const SYMBOLS: u64 = 6;

    let text_state = process.mapping(text).ok()?.state;
    let mapping = process.mapping(read_only).ok()?;
    if mapping.permission != MemoryPermission::READ || mapping.state != text_state {
        return None;
    }

    let header_offset: u32 = process.value(text.wrapping_add(4)).ok()?;
    let header = text.wrapping_add(header_offset.into());
    let [magic, dynamic_offset]: [u32; 2] = process.value(header).ok()?;
    if magic.to_le_bytes() != ModuleHeader::MAGIC {
        return None;
    }

    let (mut symbols, mut strings, mut count) = (0, 0, 0);
    let mut entry = header.wrapping_add(dynamic_offset.into());
    loop {
        let value = || process.value::<u64>(entry.wrapping_add(8)).ok();
        match process.value(entry).ok()? {
            END => break,
            HASH => {
                let hash_table = text.wrapping_add(value()?);
                count = process.value(hash_table.wrapping_add(4)).ok()?;
            }
            STRINGS => strings = text.wrapping_add(value()?),
            SYMBOLS => symbols = text.wrapping_add(value()?),
            _ => {}
        }
        entry = entry.wrapping_add(0x10);
    }
    (symbols != 0 && strings != 0 && count != 0).then_some(SymbolTable {
        symbols,
        strings,
        count,
    })
}

/// The modules that threads of the program use.
#[derive(Debug)]
pub(crate) struct ModuleList(Vec<Module>);

impl ModuleList {
    pub fn new() -> Self {
        Self(Vec::with_capacity(MODULE_COUNT_MAX))
    }

    pub fn as_slice(&self) -> &[Module] {
        &self.0
    }

    #[doc(alias = "FindModulesFromThreadInfo")]
    pub fn add_from_thread(&mut self, process: &Process, thread: &ThreadInfo, is_64_bit: bool) {
        let context = &thread.context;
        for &address in [context.pc, context.lr].iter().chain(&thread.stack_trace) {
            self.add(process, address, is_64_bit);
        }
    }

    /// Adds all modules around an address.
    #[doc(alias = "TryAddModule")]
    fn add(&mut self, process: &Process, address: u64, is_64_bit: bool) {
        let Ok(Some(mut address)) = first_module(process, address) else {
            return;
        };
        if self.0.iter().any(|module| module.contains(address)) {
            return;
        }
        while self.0.len() < MODULE_COUNT_MAX {
            let Ok(mapping) = process.mapping(address) else {
                break;
            };
            if mapping.permission == MemoryPermission::READ_EXECUTE {
                let end = mapping.base_address.wrapping_add(mapping.size);
                let module = Module::read(process, mapping.base_address, end, is_64_bit);
                self.0.push(module);
            }
            let is_end = matches!(mapping.state, MemoryState::FREE | MemoryState::INACCESSIBLE);
            let next = address.wrapping_add(mapping.size);
            if is_end || next <= address {
                break;
            }
            address = next;
        }
    }

    #[doc(alias = "SaveToFile")]
    pub fn write(&self, out: &mut ReportWriter<'_>) {
        writeln!(out, "    Number of Modules:           {:02}", self.0.len());
        for (index, module) in self.0.iter().enumerate() {
            writeln!(out, "    Module {index:02}:");
            let (start, end) = (module.start, module.end);
            writeln!(
                out,
                "        Address:                 {start:016x}-{end:016x}"
            );
            if !module.name().is_empty() {
                out.line("        Name:                    ", module.name());
            }
            out.dump("        Module Id:               ", &module.id);
        }
    }
}

/// Returns the start of the row of modules that an address is in.
#[doc(alias = "TryFindModule")]
fn first_module(process: &Process, address: u64) -> Result<Option<u64>> {
    let mut mapping = process.mapping(address)?;
    // The address can be in the data, which comes after the read-only data and the code.
    for permission in [MemoryPermission::READ_WRITE, MemoryPermission::READ] {
        if mapping.permission == permission {
            mapping = process.mapping(mapping.base_address.wrapping_sub(4))?;
        }
    }
    if mapping.permission != MemoryPermission::READ_EXECUTE {
        return Ok(None);
    }
    while mapping.base_address > 0 {
        mapping = process.mapping(mapping.base_address - 4)?;
        if mapping.state == MemoryState::FREE {
            return Ok(Some(mapping.base_address + mapping.size));
        }
    }
    Ok(None)
}
