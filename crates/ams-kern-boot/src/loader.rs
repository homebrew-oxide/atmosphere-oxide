// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Puts the kernel in its place and maps it at a random address.

use core::ops::Range;

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, VirtualAddress};
use ams_kern_core::page_table::{Access, Attributes, MemoryType, Shareability};

use crate::image::{Handover, InitialProcesses, KernelLayout, SystemRegisters};
use crate::machine::{Machine, WORD_SIZE, clear, copy, random_between};
use crate::pages::{PageAllocator, Pages};
use crate::relocation::relocate;
use crate::tables::Tables;

/// Where the kernel can be, and what its address is a multiple of. This leaves the
/// offset in such a block alone, so that large blocks fit.
const KERNEL_REGION: Range<u64> = 0xFFFF_FF80_0000_0000..0xFFFF_FFFF_FFE0_0000;
const KERNEL_ALIGNMENT: usize = 0x20_0000;

/// How much memory for page tables is mapped before anything else is.
#[doc(alias = "InitialPageTableRegionSizeMax")]
const PAGE_TABLE_REGION_SIZE: usize = 0x20_0000;

/// How large the archive with the first processes can be.
#[doc(alias = "InitialProcessBinarySizeMax")]
pub const MAX_INITIAL_PROCESSES_SIZE: usize = 12 << 20;

const INITIAL_PROCESSES_MAGIC: u32 = u32::from_le_bytes(*b"INI1");
const INITIAL_PROCESSES_HEADER_SIZE: usize = 0x10;

const CODE_AND_DATA: Attributes = normal(Access::KernelReadWriteExecute);
pub(crate) const CODE: Attributes = normal(Access::KernelReadExecute);
const CONSTANTS: Attributes = normal(Access::KernelRead);
pub(crate) const DATA: Attributes = normal(Access::KernelReadWrite);

const fn normal(access: Access) -> Attributes {
    Attributes::new(access, MemoryType::Normal, Shareability::Inner, true)
}

/// The main memory of the board.
#[derive(Clone, Copy, Debug)]
pub struct MainMemory {
    #[doc(alias = "MainMemoryAddress")]
    pub start: PhysicalAddress,
    #[doc(alias = "GetRealMemorySize")]
    pub real_size: usize,
    /// How much of it the kernel uses. This can be less than there is.
    #[doc(alias = "GetIntendedMemorySize")]
    pub intended_size: usize,
}

impl MainMemory {
    /// Returns where the kernel goes that is at `start` now. The memory that is not
    /// used is half before and half after the rest.
    #[doc(alias = "GetKernelPhysicalBaseAddress")]
    pub const fn kernel_start(&self, start: PhysicalAddress) -> PhysicalAddress {
        let unused = if self.intended_size * 2 <= self.real_size {
            0
        } else {
            self.real_size - self.intended_size
        };
        PhysicalAddress::new(start.get() + unused as u64 / 2)
    }

    /// Returns where the archive with the first processes goes.
    #[doc(alias = "GetInitialProcessBinaryLayout")]
    pub const fn initial_processes(&self) -> PhysicalAddress {
        let end = self.kernel_start(self.start).get() + self.intended_size as u64;
        PhysicalAddress::new(end - MAX_INITIAL_PROCESSES_SIZE as u64)
    }
}

/// What the loader starts with.
#[derive(Clone, Debug)]
pub struct Input {
    /// The start of the kernel.
    pub kernel: PhysicalAddress,
    /// Where the kernel says where its parts are.
    pub layout: PhysicalAddress,
    pub initial_processes: PhysicalAddress,
    /// The loader itself.
    pub loader: Range<PhysicalAddress>,
    pub memory: MainMemory,
    /// The size of the memory that the kernel shares between its slabs.
    #[doc(alias = "GetResourceRegionSizeForInit")]
    pub resource_size: usize,
}

/// A kernel that can run.
#[derive(Debug)]
pub struct Loaded {
    pub(crate) tables: Tables,
    /// Where the kernel was at first.
    original: PhysicalAddress,
    /// Where the kernel is for itself.
    pub address: VirtualAddress,
    pub handover: Handover,
    /// The end of the first stack.
    #[doc(alias = "AllocateKernelInitStack")]
    pub stack: PhysicalAddress,
}

impl Loaded {
    /// Returns the virtual and the physical address of something that was at
    /// `address` before the kernel was loaded.
    pub fn addresses_of(
        &self,
        machine: &impl Machine,
        address: PhysicalAddress,
    ) -> (VirtualAddress, PhysicalAddress) {
        let address = self.address + (address - self.original);
        (address, self.tables.physical_address(machine, address))
    }
}

/// Loads the kernel and turns on the memory management unit.
///
/// # Panics
///
/// Panics if the image is not valid or if it does not fit where it has to go.
#[doc(alias = "Main")]
pub fn load(machine: &mut impl Machine, input: &Input) -> Loaded {
    let layout = KernelLayout::load(machine, input.layout, input.kernel);
    let kernel = move_kernel(machine, input, &layout);
    let initial_processes = move_initial_processes(machine, input, kernel);

    let tables_start = kernel + layout.resource + input.resource_size;
    let mut pages = PageAllocator::new(tables_start);
    let mut tables = Tables::new(machine, &mut pages);
    let image = layout.mapped();
    for (range, attributes) in [
        (kernel..kernel + image.end, CODE_AND_DATA),
        (input.loader.clone(), CODE_AND_DATA),
        (tables_start..tables_start + PAGE_TABLE_REGION_SIZE, DATA),
    ] {
        map_identity(machine, &mut pages, &mut tables, range, attributes);
    }
    let registers = SystemRegisters::new(tables.roots());
    machine.enable_translation(&registers.with_writable_code());
    registers.store(machine, kernel + layout.system_registers);

    let address = random_address(machine, &tables, kernel, image.end);
    for (part, attributes) in [
        (layout.text.clone(), CODE),
        (layout.rodata.clone(), DATA),
        (layout.data.start..image.end, DATA),
    ] {
        let start = address + part.start;
        let physical = kernel + part.start;
        tables.map(machine, &mut pages, start, physical, part.len(), attributes);
    }
    tables.shuffle(machine, address + image.start, image.len());

    let dynamic = address + layout.dynamic;
    relocate(machine, address.get(), dynamic.get(), |machine, address| {
        tables.physical_address(machine, VirtualAddress::new(address))
    });
    // The relocations can be in the same place.
    for offset in layout.bss.clone().step_by(WORD_SIZE) {
        let word = tables.physical_address(machine, address + offset);
        machine.write(word, 0);
    }
    assert!(
        layout.init_array.is_empty(),
        "the kernel has code to run before it starts"
    );
    let rodata = address + layout.rodata.start;
    tables.reprotect(machine, rodata, layout.rodata.len(), DATA, CONSTANTS);
    let stack = pages.allocate_page(machine) + PAGE_SIZE;
    Loaded {
        tables,
        original: input.kernel,
        address,
        handover: Handover {
            pages,
            initial_processes,
        },
        stack,
    }
}

/// Moves the kernel if a part of the memory is not used.
#[doc(alias = "RelocateKernelPhysically")]
fn move_kernel(
    machine: &mut impl Machine,
    input: &Input,
    layout: &KernelLayout,
) -> PhysicalAddress {
    let start = input.memory.kernel_start(input.kernel);
    if start != input.kernel {
        // The relocations are where the bss will be.
        let size = layout.bss.end;
        let archive = input.initial_processes;
        for other in [
            input.loader.clone(),
            archive..archive + MAX_INITIAL_PROCESSES_SIZE,
        ] {
            assert!(
                start >= other.end || start + size <= other.start,
                "the kernel would overwrite something"
            );
        }
        copy(machine, start, input.kernel, size);
    }
    start
}

/// Moves the archive with the first processes to where the kernel expects it.
fn move_initial_processes(
    machine: &mut impl Machine,
    input: &Input,
    kernel: PhysicalAddress,
) -> InitialProcesses {
    let (from, to) = (input.initial_processes, input.memory.initial_processes());
    let header = machine.read(from);
    let (magic, size) = (header as u32, (header >> 32) as usize);
    let is_valid = magic == INITIAL_PROCESSES_MAGIC && size <= MAX_INITIAL_PROCESSES_SIZE;
    if is_valid {
        if from != to {
            copy(machine, to, from, size);
        }
    } else {
        clear(machine, to, INITIAL_PROCESSES_HEADER_SIZE);
    }
    let size = if is_valid { size } else { 0 };
    InitialProcesses {
        address: to.get(),
        kernel_address: kernel.get(),
        size: size.next_multiple_of(PAGE_SIZE) as u64,
    }
}

/// Maps the pages of a range where they are.
#[doc(alias = "SetupInitialIdentityMapping")]
fn map_identity(
    machine: &mut impl Machine,
    pages: &mut PageAllocator,
    tables: &mut Tables,
    range: Range<PhysicalAddress>,
    attributes: Attributes,
) {
    let start = range.start.align_down(PAGE_SIZE);
    let size = range.end.align_up(PAGE_SIZE) - start;
    let address = VirtualAddress::new(start.get());
    tables.map(machine, pages, address, start, size, attributes);
}

/// Finds an address for a kernel at `physical` with this size.
#[doc(alias = "GetRandomKernelBaseAddress")]
fn random_address(
    machine: &mut impl Machine,
    tables: &Tables,
    physical: PhysicalAddress,
    size: usize,
) -> VirtualAddress {
    let offset = physical.offset_in(KERNEL_ALIGNMENT);
    let size = (offset + size).next_multiple_of(KERNEL_ALIGNMENT);
    let alignment = KERNEL_ALIGNMENT as u64;
    let first = KERNEL_REGION.start / alignment;
    let last = (KERNEL_REGION.end - 1) / alignment;
    loop {
        let start = random_between(machine, first, last) * alignment;
        let fits = start
            .checked_add(size as u64)
            .is_some_and(|end| end <= KERNEL_REGION.end);
        let start = VirtualAddress::new(start);
        if fits && tables.is_free(machine, start, size) {
            return start + offset;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::testing::{Image, START, Simulated, addend};

    const GIB: usize = 1 << 30;
    const KERNEL: PhysicalAddress = PhysicalAddress::new(START.get() + 0x6_0000);
    const ARCHIVE: PhysicalAddress = PhysicalAddress::new(KERNEL.get() + 0x8000);
    const LOADER: PhysicalAddress = PhysicalAddress::new(KERNEL.get() + 0x9000);

    fn input(image: &Image, real_size: usize, intended_size: usize) -> Input {
        Input {
            kernel: KERNEL,
            layout: KERNEL + image.layout,
            initial_processes: ARCHIVE,
            loader: LOADER..LOADER + 0x2FF8,
            memory: MainMemory {
                start: START,
                real_size,
                intended_size,
            },
            resource_size: 0x100_0000,
        }
    }

    fn machine(image: &Image, seed: u64, header: [u64; 2]) -> Simulated {
        let mut machine = Simulated::with_seed(START, 8 * GIB, seed);
        image.store(&mut machine, KERNEL);
        machine.write(ARCHIVE, header[0]);
        machine.write(ARCHIVE + 8, header[1]);
        machine
    }

    fn archive_header(size: u64) -> [u64; 2] {
        [u64::from(INITIAL_PROCESSES_MAGIC) | size << 32, 1]
    }

    /// Checks what the kernel finds at its virtual addresses.
    fn check_kernel(machine: &Simulated, image: &Image, loaded: &Loaded) {
        let read = |offset| {
            let address = loaded.address + offset;
            machine.read(loaded.tables.physical_address(machine, address))
        };
        let registers = image.system_registers..image.system_registers + 0x28;
        for offset in (0..image.bss_end).step_by(WORD_SIZE) {
            if registers.contains(&offset) {
                continue;
            }
            let expected = if image.relocations.contains(&offset) {
                loaded.address.get() + addend(offset)
            } else if offset >= image.data_end {
                0
            } else {
                image.word(offset)
            };
            assert_eq!(read(offset), expected, "at {offset:#x}");
        }
        let mut stored = machine.registers.unwrap();
        stored.sctlr |= 1 << 19;
        let words: &[u64] = bytemuck::cast_slice(core::slice::from_ref(&stored));
        for (offset, word) in registers.step_by(WORD_SIZE).zip(words) {
            assert_eq!(read(offset), *word);
        }
    }

    #[test]
    fn a_kernel_is_mapped_at_random_addresses() {
        let image = Image::default();
        let mut addresses = BTreeSet::new();
        for seed in 1..20 {
            let mut machine = machine(&image, seed, archive_header(0x18));
            let loaded = load(&mut machine, &input(&image, 4 * GIB, 4 * GIB));
            check_kernel(&machine, &image, &loaded);
            assert!(KERNEL_REGION.contains(&loaded.address.get()));
            assert_eq!(loaded.address.offset_in(KERNEL_ALIGNMENT), 0x6_0000);
            addresses.insert(loaded.address.get());

            let (address, physical) = loaded.addresses_of(&machine, KERNEL + 0x1238);
            assert_eq!(address, loaded.address + 0x1238);
            assert_eq!(machine.read(physical), image.word(0x1238));

            let archive = loaded.handover.initial_processes;
            let expected = START + 4 * GIB - MAX_INITIAL_PROCESSES_SIZE;
            assert_eq!(archive.address, expected.get());
            assert_eq!(archive.kernel_address, KERNEL.get());
            assert_eq!(archive.size, 0x1000);
            let stack = loaded.stack - PAGE_SIZE;
            assert!(stack >= KERNEL + image.bss_end + 0x100_0000);
            assert!(loaded.stack <= loaded.handover.pages.end());
            assert_eq!(machine.instructions, [(KERNEL, image.bss_end)]);
        }
        assert!(addresses.len() > 10);
    }

    #[test]
    fn parts_of_the_kernel_have_different_permissions() {
        let image = Image::default();
        let mut machine = machine(&image, 1, archive_header(0x18));
        let mut loaded = load(&mut machine, &input(&image, 4 * GIB, 4 * GIB));
        for (offset, size, attributes) in [
            (0, 0x3000, CODE),
            (0x3000, 0x2000, CONSTANTS),
            (0x5000, 0x3000, DATA),
        ] {
            let address = loaded.address + offset;
            // This panics if they are different.
            loaded
                .tables
                .reprotect(&mut machine, address, size, attributes, DATA);
        }
        let end = loaded.address + image.bss_end;
        assert!(loaded.tables.is_free(&machine, end, 0x1000));
    }

    #[test]
    fn the_archive_moves_to_the_end_of_the_memory() {
        let image = Image::default();
        let end = START + 4 * GIB - MAX_INITIAL_PROCESSES_SIZE;
        let mut machine = machine(&image, 1, archive_header(0x1018));
        for offset in (0x10..0x1018).step_by(WORD_SIZE) {
            machine.write(ARCHIVE + offset, offset as u64);
        }
        let loaded = load(&mut machine, &input(&image, 4 * GIB, 4 * GIB));
        machine.registers = None;
        assert_eq!(loaded.handover.initial_processes.size, 0x2000);
        assert_eq!(machine.read(end), archive_header(0x1018)[0]);
        assert_eq!(machine.read(end + 0x1010), 0x1010);
    }

    #[test]
    fn a_kernel_starts_without_an_archive() {
        let image = Image::default();
        let too_large = archive_header(MAX_INITIAL_PROCESSES_SIZE as u64 + 1);
        for header in [[0, 0], [too_large[0] ^ 1, 0], too_large] {
            let mut machine = machine(&image, 1, header);
            let end = START + 4 * GIB - MAX_INITIAL_PROCESSES_SIZE;
            machine.write(end, archive_header(0x18)[0]);
            let loaded = load(&mut machine, &input(&image, 4 * GIB, 4 * GIB));
            machine.registers = None;
            assert_eq!(loaded.handover.initial_processes.size, 0);
            assert_eq!(machine.read(end), 0);
        }
    }

    #[test]
    fn unused_memory_is_on_both_sides() {
        let image = Image::default();
        let mut machine = machine(&image, 1, archive_header(0x18));
        let loaded = load(&mut machine, &input(&image, 6 * GIB, 4 * GIB));
        check_kernel(&machine, &image, &loaded);
        let archive = loaded.handover.initial_processes;
        assert_eq!(archive.kernel_address, (KERNEL + GIB).get());
        let expected = START + 5 * GIB - MAX_INITIAL_PROCESSES_SIZE;
        assert_eq!(archive.address, expected.get());
        // An address in the kernel is still relative to where it was.
        let (address, physical) = loaded.addresses_of(&machine, KERNEL + 0x18);
        assert_eq!(address, loaded.address + 0x18);
        assert_eq!(machine.read(physical), image.word(0x18));
        // Twice as much memory is not used at all.
        let memory = input(&image, 8 * GIB, 4 * GIB).memory;
        assert_eq!(memory.kernel_start(KERNEL), KERNEL);
        assert_eq!(
            memory.initial_processes(),
            START + 4 * GIB - MAX_INITIAL_PROCESSES_SIZE
        );
    }

    #[test]
    #[should_panic(expected = "would overwrite")]
    fn a_kernel_does_not_move_over_the_loader() {
        let image = Image::default();
        let mut machine = machine(&image, 1, archive_header(0x18));
        load(&mut machine, &input(&image, 4 * GIB, 4 * GIB - 0x1_4000));
    }

    #[test]
    #[should_panic(expected = "code to run")]
    fn a_kernel_has_no_initializers() {
        let image = Image {
            init_array_size: 8,
            ..Image::default()
        };
        let mut machine = machine(&image, 1, archive_header(0x18));
        load(&mut machine, &input(&image, 4 * GIB, 4 * GIB));
    }

    #[test]
    fn large_kernels_have_large_blocks() {
        let image = Image {
            rodata: 0x9_0000,
            rodata_end: 0xB_0000,
            data_end: 0xB_1000,
            bss_end: 0x12_0000,
            layout: 0x9_0014,
            system_registers: 0x9_0100,
            dynamic: 0x9_1000,
            init_array_size: 0,
            relocations: [0xA_0000, 0xB_0800].to_vec(),
        };
        let mut machine = Simulated::with_seed(START, 8 * GIB, 7);
        image.store(&mut machine, KERNEL);
        let mut input = input(&image, 4 * GIB, 4 * GIB);
        input.initial_processes = KERNEL + 0x12_0000;
        input.loader = KERNEL + 0x12_1000..KERNEL + 0x12_3000;
        let loaded = load(&mut machine, &input);
        check_kernel(&machine, &image, &loaded);
    }
}
