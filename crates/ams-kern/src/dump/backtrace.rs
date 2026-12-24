// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Where a process was, with the names of its modules and functions.

use core::fmt::{self, Write};

use ams_kern_arch::exception::ExceptionContext;
use ams_kern_core::address::{PAGE_SIZE, ProcessAddress};
use ams_kern_core::memory::{Attribute, Permission, State};
use bytemuck::{Pod, Zeroable};

use super::Text;
use crate::memory;
use crate::process::Process;

/// The number of calls after which this stops.
const MAX_FRAMES: usize = 0x20;

/// The size of an instruction, except for the short ones.
const INSTRUCTION_SIZE: u64 = 4;

/// Reads a value that the process can read itself.
#[doc(alias = "ReadValue")]
pub(super) fn read<T: Pod>(process: &Process, mut address: ProcessAddress) -> Option<T> {
    let table = process.page_table();
    let linear = memory::get().linear();
    let mut value = T::zeroed();
    let mut left = bytemuck::bytes_of_mut(&mut value);
    while !left.is_empty() {
        let block = table.query(address).ok()?;
        if !block.permission.contains(Permission::USER_READ) {
            return None;
        }
        let size = left.len().min(PAGE_SIZE - address.offset_in(PAGE_SIZE));
        let (part, rest) = left.split_at_mut(size);
        let from = table.physical_address(address)?;
        if !linear.contains(from, size) {
            return None;
        }
        linear.read(from, part);
        left = rest;
        address += size;
    }
    Some(value)
}

#[doc(alias = "PrintRegister")]
pub(super) fn print_registers(out: &mut dyn Write, registers: &ExceptionContext) -> fmt::Result {
    let ExceptionContext { x, sp, psr, .. } = registers;
    writeln!(out, "Registers")?;
    let (general, sp, lr) = if registers.psr & ExceptionContext::PSR_AARCH32 == 0 {
        (&x[..30], *sp, x[30])
    } else {
        (&x[..13], x[13], x[14])
    };
    for (index, value) in general.iter().enumerate() {
        writeln!(out, "   X[{index:2}]: {value:#018x}")?;
    }
    let (pc, tpidr) = (registers.pc, registers.tpidr);
    writeln!(out, "   LR:    {lr:#018x}\n   SP:    {sp:#018x}")?;
    writeln!(out, "   PC:    {pc:#018x}\n   PSR:   {psr:#010x}")?;
    writeln!(out, "   TPIDR: {tpidr:#018x}")
}

#[doc(alias = "PrintBacktrace")]
pub(super) fn print(
    out: &mut dyn Write,
    process: &Process,
    registers: &ExceptionContext,
) -> fmt::Result {
    writeln!(out, "User Backtrace")?;
    print_address(out, process, registers.pc, registers.pc)?;
    let x = &registers.x;
    let is_64_bit = registers.psr & ExceptionContext::PSR_AARCH32 == 0;
    let (mut frame, link) = if is_64_bit {
        (x[29], x[30])
    } else {
        (x[11], x[14])
    };
    let mut print_return = |address: u64| {
        print_address(
            out,
            process,
            address,
            address.wrapping_sub(INSTRUCTION_SIZE),
        )
    };
    print_return(link)?;
    for _ in 0..MAX_FRAMES {
        let next = if is_64_bit {
            read_frame(process, frame)
        } else {
            read_short_frame(process, frame, x[13])
        };
        let Some((next, link)) = next else {
            break;
        };
        print_return(link)?;
        frame = next;
    }
    Ok(())
}

/// Returns the address of the next frame and the one to which this returns.
fn read_frame(process: &Process, frame: u64) -> Option<(u64, u64)> {
    let address = ProcessAddress::new(frame);
    if address.is_null() || !address.is_aligned(size_of::<[u64; 2]>()) {
        return None;
    }
    let [next, link] = read_from_stack(process, address)?;
    Some((next, link))
}

/// Like [`read_frame`] for a process with 32 bits. The register for the frame can
/// point to either of its two values.
fn read_short_frame(process: &Process, frame: u64, stack: u64) -> Option<(u64, u64)> {
    const SIZE: usize = size_of::<u32>();

    let address = ProcessAddress::new(frame);
    if address.is_null() || !address.is_aligned(SIZE) {
        return None;
    }
    let next = u64::from(read_from_stack::<u32>(process, address)?);
    let link = if (stack..stack + PAGE_SIZE as u64).contains(&next) {
        address + SIZE
    } else {
        ProcessAddress::new(frame.wrapping_sub(SIZE as u64))
    };
    let link = read_from_stack::<u32>(process, link)?;
    Some((next, link.into()))
}

fn read_from_stack<T: Pod>(process: &Process, address: ProcessAddress) -> Option<T> {
    let block = process.page_table().query(address).ok()?;
    let is_normal = block.state.contains(State::REFERENCE_COUNTED)
        && !block.attribute.contains(Attribute::UNCACHED);
    is_normal.then(|| read(process, address)).flatten()
}

/// Prints an address, together with the function that contains `inside`.
#[doc(alias = "PrintCodeAddress")]
fn print_address(out: &mut dyn Write, process: &Process, address: u64, inside: u64) -> fmt::Result {
    let Some(module) = Module::find(process, ProcessAddress::new(address)) else {
        return writeln!(out, "   {address:#018x}");
    };
    let start = module.start.get();
    let offset = address - start;
    let mut name = [0; 0x20];
    let location = match module.name(&mut name) {
        Some(()) => format_args!("{} + {offset:#x}", Text(&name)),
        None => format_args!("{start:#x} + {offset:#x}"),
    };
    let mut name = [0; 0x80];
    let function = match process.is_64_bit() {
        true => module.function(ProcessAddress::new(inside), &mut name),
        false => None,
    };
    match function {
        Some(function) => {
            let (name, offset) = (Text(&name), address - function.get());
            writeln!(
                out,
                "   {address:#018x} [{location}] ({name} + {offset:#x})"
            )
        }
        None => writeln!(out, "   {address:#018x} [{location}]"),
    }
}

/// Code of a process that was loaded together.
struct Module<'a> {
    process: &'a Process,
    /// The start of the instructions.
    start: ProcessAddress,
    state: State,
}

/// The places of the tables with the functions.
#[derive(Default)]
struct SymbolTable {
    symbols: ProcessAddress,
    names: ProcessAddress,
    count: u32,
}

/// An entry of a symbol table in an ELF file.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Symbol {
    name: u32,
    info: u8,
    other: u8,
    section: u16,
    value: u64,
    size: u64,
}

impl<'a> Module<'a> {
    /// Finds the module with an instruction.
    fn find(process: &'a Process, address: ProcessAddress) -> Option<Self> {
        let table = process.page_table();
        let mut block = table.query(address).ok()?;
        let state = block.state;
        if state != State::CODE && state != State::ALIAS_CODE {
            return None;
        }
        let is_text = |permission| permission == Permission::USER_READ_EXECUTE;
        if !is_text(block.permission) {
            return None;
        }
        loop {
            let start = block.address;
            block = table
                .query(ProcessAddress::new(start.get().wrapping_sub(1)))
                .ok()?;
            if block.state != state || !is_text(block.permission) {
                return Some(Self {
                    process,
                    start,
                    state,
                });
            }
        }
    }

    /// Reads the name, which is at the start of the constants.
    #[doc(alias = "GetModuleName")]
    fn name(&self, name: &mut [u8]) -> Option<()> {
        let table = self.process.page_table();
        let mut block = table.query(self.start).ok()?;
        while block.permission != Permission::USER_READ {
            block = table.query(block.address + block.size).ok()?;
            if block.state != self.state {
                return None;
            }
        }
        let [zero, size]: [u32; 2] = read(self.process, block.address)?;
        // The last byte stays zero.
        if zero != 0 || !(1..name.len()).contains(&(size as usize)) {
            return None;
        }
        let characters = block.address + size_of::<[u32; 2]>();
        for (index, byte) in name[..size as usize].iter_mut().enumerate() {
            *byte = read(self.process, characters + index).filter(u8::is_ascii)?;
        }
        Some(())
    }

    /// Finds the function that contains an address, and reads its name. The last
    /// byte of `name` stays zero.
    fn function(&self, inside: ProcessAddress, name: &mut [u8]) -> Option<ProcessAddress> {
        const FUNCTION: u8 = 2;
        const UNDEFINED: u16 = 0;
        const FIRST_RESERVED: u16 = 0xFF00;

        let table = self.symbol_table()?;
        for index in 0..table.count as usize {
            let address = table.symbols + index * size_of::<Symbol>();
            let symbol: Symbol = read(self.process, address)?;
            let start = self.start + symbol.value as usize;
            let is_function = symbol.info & 0xF == FUNCTION
                && symbol.section != UNDEFINED
                && symbol.section < FIRST_RESERVED;
            if !is_function || inside < start || (inside - start) as u64 >= symbol.size {
                continue;
            }
            let from = table.names + symbol.name as usize;
            let (_, characters) = name.split_last_mut()?;
            for (index, byte) in characters.iter_mut().enumerate() {
                *byte = read(self.process, from + index)?;
                if *byte == 0 {
                    break;
                }
            }
            return Some(start);
        }
        None
    }

    /// Finds the symbols with the header of the module, whose place is in the
    /// second word.
    fn symbol_table(&self) -> Option<SymbolTable> {
        const MAGIC: [u8; 4] = *b"MOD0";
        #[doc(alias = "DT_HASH")]
        const HASH: u64 = 4;
        #[doc(alias = "DT_STRTAB")]
        const NAMES: u64 = 5;
        #[doc(alias = "DT_SYMTAB")]
        const SYMBOLS: u64 = 6;

        let offset: u32 = read(self.process, self.start + size_of::<u32>())?;
        let header = self.start + offset as usize;
        if read(self.process, header) != Some(MAGIC) {
            return None;
        }
        let offset: u32 = read(self.process, header + MAGIC.len())?;
        let mut entry = header + offset as usize;
        let mut table = SymbolTable::default();
        loop {
            let [tag, value]: [u64; 2] = read(self.process, entry)?;
            let address = self.start + value as usize;
            match tag {
                0 => break,
                // The second word is the number of chains, which is the number of
                // symbols.
                HASH => table.count = read(self.process, address + size_of::<u32>())?,
                NAMES => table.names = address,
                SYMBOLS => table.symbols = address,
                _ => {}
            }
            entry += size_of::<[u64; 2]>();
        }
        (!table.symbols.is_null() && !table.names.is_null()).then_some(table)
    }
}
