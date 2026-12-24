// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The processes that start with the kernel.
//!
//! They are in an archive that the loader has put into memory. The archive is as
//! trustworthy as the kernel itself, so every mistake in it is a panic.

use core::mem::offset_of;
use core::ops::Range;
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
use core::sync::atomic::Ordering::Relaxed;

use ams_common::TargetFirmware;
use ams_compression::blz;
use ams_kern::process::Process;
use ams_kern::{kernel, memory};
use ams_kern_base::resource_limit::Reservation;
use ams_kern_base::slab::KRef;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::cpu::Priority;
use ams_kern_core::memory::{Permission, State};
use ams_kern_core::resource::Resource;
use ams_kern_memory::linear::LinearMap;
use ams_kern_memory::memory::KernelMemory;
use ams_kern_memory::pages::group::{OpenPages, PageGroup};
use ams_kern_memory::pages::manager::{Direction, Placement, Pool};
use ams_kern_memory::random::Random;
use ams_kern_memory::resource::SystemResource;
use ams_kern_memory::tables::{AddressSpace, RegionKind, RegionSizes};
use ams_svc::{
    CreateProcessParameter, CreateProcessParameterFlag as ProcessFlags, MemoryPermission,
};
use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};

/// Where code can start in an address space.
#[doc(alias = "KernelAslrAlignment")]
const CODE_ALIGNMENT: usize = 0x20_0000;

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "InitialProcessBinaryHeader")]
struct ArchiveHeader {
    magic: [u8; 4],
    size: u32,
    num_processes: u32,
    reserved: u32,
}

const _: () = assert!(size_of::<ArchiveHeader>() == 0x10);

impl ArchiveHeader {
    const MAGIC: [u8; 4] = *b"INI1";
}

bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    struct Flags: u8 {
        const HAS_PACKED_CODE = 1 << 0;
        const HAS_PACKED_CONSTANTS = 1 << 1;
        const HAS_PACKED_VARIABLES = 1 << 2;
        #[doc(alias = "Is64Bit")]
        const IS_64_BIT = 1 << 3;
        #[doc(alias = "Is64BitAddressSpace")]
        const HAS_64_BIT_ADDRESS_SPACE = 1 << 4;
        #[doc(alias = "UsesSecureMemory")]
        const USES_SECURE_MEMORY = 1 << 5;
        #[doc(alias = "IsImmortal")]
        const IS_IMMORTAL = 1 << 6;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
struct Segment {
    address: u32,
    size: u32,
    packed_size: u32,
    /// The affinity mask, the size of the stack or nothing.
    attribute: u32,
}

impl Segment {
    /// Returns the bytes of the segment in the memory of the process.
    fn range(&self) -> Range<usize> {
        let start = self.address as usize;
        start..start + self.size as usize
    }

    /// Returns the size of all pages that the segment uses.
    fn page_size(&self) -> usize {
        (self.size as usize).next_multiple_of(PAGE_SIZE)
    }
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "KInitialProcessHeader")]
struct Header {
    magic: [u8; 4],
    name: [u8; 12],
    program_id: u64,
    version: u32,
    priority: u8,
    ideal_core: u8,
    reserved: u8,
    flags: u8,
    /// Code, constants and variables.
    segments: [Segment; 3],
    bss_address: u32,
    bss_size: u32,
    padding: [[u32; 2]; 5],
    capabilities: [u32; 32],
}

const _: () = {
    assert!(size_of::<Header>() == 0x100);
    assert!(offset_of!(Header, segments) == 0x20);
    assert!(offset_of!(Header, bss_address) == 0x50);
    assert!(offset_of!(Header, capabilities) == 0x80);
};

impl Header {
    const MAGIC: [u8; 4] = *b"KIP1";

    const fn flags(&self) -> Flags {
        Flags::from_bits_retain(self.flags)
    }

    const fn stack_size(&self) -> usize {
        self.segments[1].attribute as usize
    }

    fn packed_size(&self) -> usize {
        let sizes = self.segments.map(|segment| segment.packed_size as usize);
        sizes.iter().sum()
    }

    /// Returns the part of the memory that has no data in the archive.
    fn bss(&self) -> Range<usize> {
        let start = self.bss_address as usize;
        start..start + self.bss_size as usize
    }

    /// Returns how much memory the process needs for its segments.
    #[doc(alias = "GetSize")]
    fn size(&self) -> usize {
        let end = match self.bss_size {
            0 => self.segments[2].range().end,
            _ => self.bss().end,
        };
        end.next_multiple_of(PAGE_SIZE)
    }

    fn check(&self) {
        let [code, constants, variables] = &self.segments;
        assert!(
            self.segments
                .iter()
                .all(|segment| (segment.address as usize).is_multiple_of(PAGE_SIZE)),
            "a segment does not have its own pages"
        );
        assert!(
            code.address == 0
                && code.page_size() <= constants.address as usize
                && constants.address as usize + constants.page_size() <= variables.address as usize
                && variables.range().end <= self.bss().start,
            "the segments are not in order"
        );
        let flags = self.flags();
        assert!(
            flags.contains(Flags::IS_64_BIT) || !flags.contains(Flags::HAS_64_BIT_ADDRESS_SPACE),
            "the process cannot use its address space"
        );
    }

    /// Chooses an address for the process, and returns what it is created with.
    #[doc(alias = "MakeCreateProcessParameter")]
    fn parameter(&self, firmware: TargetFirmware, random: &Random) -> CreateProcessParameter {
        self.check();
        let (space, kind) = if !self.flags().contains(Flags::HAS_64_BIT_ADDRESS_SPACE) {
            (ProcessFlags::ADDRESS_SPACE_32_BIT, RegionKind::MapSmall)
        } else if firmware >= TargetFirmware::V2_0_0 {
            (ProcessFlags::ADDRESS_SPACE_64_BIT_39, RegionKind::MapHuge)
        } else {
            (ProcessFlags::ADDRESS_SPACE_64_BIT_36, RegionKind::MapSmall)
        };
        let mut flags =
            space | ProcessFlags::ENABLE_ASLR | ProcessFlags::DISABLE_DEVICE_ADDRESS_SPACE_MERGE;
        flags.set(
            ProcessFlags::IS_64_BIT,
            self.flags().contains(Flags::IS_64_BIT),
        );

        let space = AddressSpace::new(flags, &RegionSizes::DEFAULT);
        let start = space.start(kind).get() as usize;
        let end = start + space.size(kind);
        let size = self.size();
        let first_end = (start + size).next_multiple_of(CODE_ALIGNMENT);
        let last_choice = (end / CODE_ALIGNMENT)
            .checked_sub(first_end / CODE_ALIGNMENT)
            .expect("the process fits into its address space");
        CreateProcessParameter {
            name: self.name,
            version: self.version,
            program_id: self.program_id,
            code_address: (start + random.up_to(last_choice) * CODE_ALIGNMENT) as u64,
            code_num_pages: (size / PAGE_SIZE) as i32,
            flags,
            ..Default::default()
        }
    }

    /// Fills the memory of the process, which nothing else may use.
    #[doc(alias = "Load")]
    fn load(&self, memory: &'static KernelMemory, mut data: PhysicalAddress, pages: &PageGroup) {
        let linear = memory.linear();
        for block in pages.blocks() {
            linear.fill(block.start, block.size(), 0);
        }
        let packed = [
            Flags::HAS_PACKED_CODE,
            Flags::HAS_PACKED_CONSTANTS,
            Flags::HAS_PACKED_VARIABLES,
        ];
        for (segment, flag) in self.segments.iter().zip(packed) {
            let packed_size = segment.packed_size as usize;
            let mut segment_pages = PageGroup::new(&SystemResource::System(memory));
            pages
                .copy_range_to(
                    &mut segment_pages,
                    segment.address as usize,
                    segment.page_size(),
                )
                .expect("there are entries for the pages");
            // Some processes have more data than memory. The rest is not used.
            let mut copied = 0;
            for block in segment_pages.blocks() {
                let size = block.size().min(packed_size - copied);
                linear.copy(block.start, data + copied, size);
                copied += size;
            }
            data += packed_size;
            if self.flags().contains(flag) {
                unpack(memory, &segment_pages, packed_size);
            }
        }
    }

    #[doc(alias = "SetMemoryPermissions")]
    fn set_permissions(&self, process: &Process) {
        let [code, constants, variables] = self.segments.map(|segment| segment.range());
        let variables = match (variables.is_empty(), self.bss_size) {
            (_, 0) => variables,
            (true, _) => self.bss(),
            (false, _) => variables.start..self.bss().end,
        };
        let base = process.program().code_address;
        for (range, permission) in [
            (code, MemoryPermission::READ_EXECUTE),
            (constants, MemoryPermission::READ),
            (variables, MemoryPermission::READ_WRITE),
        ] {
            if !range.is_empty() {
                let size = range.len().next_multiple_of(PAGE_SIZE);
                process
                    .page_table()
                    .set_process_memory_permission(base + range.start, size, permission)
                    .expect("the process has the memory");
            }
        }
    }

    /// Creates the process from its data in the archive.
    fn create(&self, memory: &'static KernelMemory, data: PhysicalAddress) -> KRef<Process> {
        let firmware = kernel::target_firmware();
        let flags = self.flags();
        let parameter = self.parameter(firmware, memory.random());
        let is_secure =
            flags.contains(Flags::USES_SECURE_MEMORY) && firmware >= TargetFirmware::V2_0_0;
        let pool = if is_secure {
            Pool::SECURE
        } else {
            Pool::UNSAFE
        };

        let limit = kernel::system_resource_limit();
        let size = self.size();
        let reservation = Reservation::new(limit, Resource::PhysicalMemory, size as i64)
            .expect("the limit has space for the process");
        let placement = Placement {
            pool,
            direction: Direction::FromFront,
        };
        let mut pages = PageGroup::new(&SystemResource::System(memory));
        memory
            .manager()
            .allocate(&mut pages, size / PAGE_SIZE, 1, placement)
            .expect("there is memory for the process");
        let pages = OpenPages::adopt(pages);
        self.load(memory, data, pages.group());

        let process = Process::new_initial(
            &parameter,
            pages.group(),
            &self.capabilities,
            limit,
            pool,
            flags.contains(Flags::IS_IMMORTAL),
        )
        .expect("the process is valid");
        reservation.commit();
        self.set_permissions(&process);
        process.set_ideal_core(self.ideal_core.into());
        process
    }
}

/// Unpacks a segment in its own pages, which nothing else may use. They can be from
/// everywhere, so the kernel maps them next to each other for that.
fn unpack(memory: &'static KernelMemory, pages: &PageGroup, packed_size: usize) {
    let table = memory.page_table();
    let region = memory.temporary_region();
    let address = table
        .map_group_in(region, pages, State::KERNEL, Permission::KERNEL_READ_WRITE)
        .expect("there is space for the segment");
    let size = pages.num_pages() * PAGE_SIZE;
    change_mapped(memory, address, size, |bytes| {
        blz::decompress_in_place(bytes, packed_size).expect("the segment can be unpacked");
    });
    table
        .unmap_group(address, pages, State::KERNEL)
        .expect("the segment is mapped");
}

/// Changes memory that the kernel has mapped for the caller alone.
#[allow(unsafe_code)]
#[cfg(any(target_os = "none", target_os = "horizon"))]
fn change_mapped(
    _: &KernelMemory,
    address: ProcessAddress,
    size: usize,
    change: impl FnOnce(&mut [u8]),
) {
    let start = core::ptr::with_exposed_provenance_mut(address.get() as usize);
    // SAFETY: The memory is mapped, and every byte has a value. The caller promises
    // that nothing else uses it.
    change(unsafe { core::slice::from_raw_parts_mut(start, size) });
}

/// Changes a copy of the memory, because only the kernel itself has its addresses.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn change_mapped(
    memory: &KernelMemory,
    address: ProcessAddress,
    size: usize,
    change: impl FnOnce(&mut [u8]),
) {
    use std::vec::Vec;

    use ams_kern_arch::user::simulated::Access;

    let table = memory.page_table();
    let pages = (0..size).step_by(PAGE_SIZE).map(|offset| {
        let page = table.simulated_page(address + offset, Access::PrivilegedRead);
        page.expect("the page is mapped")
    });
    let mapped: Vec<_> = pages.flatten().collect();
    let mut bytes: Vec<_> = mapped.iter().map(|byte| byte.load(Relaxed)).collect();
    change(&mut bytes);
    for (byte, value) in mapped.iter().zip(bytes) {
        byte.store(value, Relaxed);
    }
}

/// The archive with all processes that start with the kernel.
#[doc(alias = "g_initial_process_binary_header")]
#[derive(Clone, Debug)]
pub struct InitialProcesses {
    start: PhysicalAddress,
    size: usize,
    num_processes: usize,
}

impl InitialProcesses {
    /// Finds the archive at `start`. It has `num_bytes`, which are whole pages.
    ///
    /// # Panics
    ///
    /// Panics if there is no valid archive. The other functions do the same if one
    /// of the processes is not valid.
    #[doc(alias = "LoadInitialProcessBinaryHeader")]
    pub fn new(memory: &LinearMap, start: PhysicalAddress, num_bytes: usize) -> Self {
        let mut header = ArchiveHeader::zeroed();
        memory.read(start, bytemuck::bytes_of_mut(&mut header));
        assert_eq!(header.magic, ArchiveHeader::MAGIC, "there is no archive");
        let size = header.size as usize;
        assert_eq!(size.next_multiple_of(PAGE_SIZE), num_bytes);
        Self {
            start,
            size,
            num_processes: header.num_processes as usize,
        }
    }

    /// Returns the pages of the archive that must not be used for something else.
    pub fn pages(&self) -> Range<PhysicalAddress> {
        self.start..self.start + self.size.next_multiple_of(PAGE_SIZE)
    }

    /// Returns the headers of all processes, and where their data is.
    fn processes<'a>(
        &self,
        memory: &'a LinearMap,
    ) -> impl Iterator<Item = (Header, PhysicalAddress)> + use<'a> {
        let mut next = self.start + size_of::<ArchiveHeader>();
        let end = self.start + self.size;
        (0..self.num_processes).map(move |_| {
            let mut header = Header::zeroed();
            let data = next + size_of::<Header>();
            assert!(data <= end, "the archive ends in a process");
            memory.read(next, bytemuck::bytes_of_mut(&mut header));
            assert_eq!(header.magic, Header::MAGIC, "there is no process");
            next = data + header.packed_size();
            assert!(next <= end, "the archive ends in a process");
            (header, data)
        })
    }

    /// Returns how much memory the processes need that devices cannot reach.
    #[doc(alias = "GetInitialProcessesSecureMemorySize")]
    pub fn secure_memory_size(&self, memory: &LinearMap) -> usize {
        self.processes(memory)
            .map(|(header, _)| header)
            .filter(|header| header.flags().contains(Flags::USES_SECURE_MEMORY))
            .map(|header| header.size() + header.stack_size().next_multiple_of(PAGE_SIZE))
            .sum()
    }

    /// Creates all processes, and starts their main threads. These only run when the
    /// kernel is [ready](kernel::set_ready). The archive is free afterwards.
    ///
    /// Its pages must have a reference and count for the limit of the system.
    #[doc(alias = "CreateAndRunInitialProcesses")]
    pub fn start(self) {
        let memory = memory::get();
        for (header, data) in self.processes(memory.linear()) {
            let process = header.create(memory, data);
            let priority = Priority::new(header.priority.into()).expect("the priority exists");
            Process::run(&process, priority, header.stack_size()).expect("the process starts");
        }
        let Range { start, end } = self.pages();
        memory.manager().close(start, (end - start) / PAGE_SIZE);
        let limit = kernel::system_resource_limit();
        limit.release(Resource::PhysicalMemory, (end - start) as i64);
    }
}

#[cfg(test)]
mod tests {
    use std::vec;
    use std::vec::Vec;

    use ams_kern::exception::CallTable;
    use ams_kern::simulation::{Simulation, capabilities};
    use ams_kern::sync;
    use ams_kern_arch::user::simulated::Access;
    use ams_kern_core::scheduler::Timeout;
    use ams_kern_memory::testing::panics;
    use ams_svc::{MemoryState, ProcessState};

    use super::*;

    static NO_CALLS: CallTable = CallTable {
        calls_64: [None; 0xC0],
        calls_32: [None; 0xC0],
    };

    /// A process with two pages of code, a few constants, variables and three pages
    /// without data.
    fn header() -> Header {
        let segment = |address, size, attribute| Segment {
            address,
            size,
            packed_size: size,
            attribute,
        };
        // These processes can use all cores and priorities, so only the number of
        // handles is left.
        let mut words = [u32::MAX; 32];
        words[0] = capabilities(&[])[1];
        Header {
            magic: Header::MAGIC,
            name: *b"initial\0\0\0\0\0",
            program_id: 0x0100_0000_0000_0042,
            version: 3,
            priority: 44,
            ideal_core: 0,
            reserved: 0,
            flags: (Flags::IS_64_BIT | Flags::HAS_64_BIT_ADDRESS_SPACE).bits(),
            segments: [
                segment(0, 0x1804, 0),
                segment(0x2000, 0x20, 0x4000),
                segment(0x4000, 0x1000, 0),
            ],
            bss_address: 0x5000,
            bss_size: 0x2010,
            padding: [[0; 2]; 5],
            capabilities: words,
        }
    }

    /// Returns the bytes of a segment, which are not random.
    fn content(segment: &Segment) -> Vec<u8> {
        let seed = segment.address / 0x1000 + 1;
        let bytes = (0..segment.size).map(|index| (index / 9 * seed) as u8);
        bytes.collect()
    }

    /// Adds a process to an archive, with segments that are packed if it says so. The
    /// others have as much data as the header says.
    fn add(archive: &mut Vec<u8>, mut header: Header) {
        let flags = [1, 2, 4].map(|bit| header.flags & bit != 0);
        let mut data = Vec::new();
        for (segment, is_packed) in header.segments.iter_mut().zip(flags) {
            let mut bytes = content(segment);
            bytes.resize(segment.packed_size as usize, 0xEE);
            if is_packed {
                bytes = ams_pack::blz::compress(&bytes);
            }
            segment.packed_size = bytes.len() as u32;
            data.extend(bytes);
        }
        archive.extend(bytemuck::bytes_of(&header));
        archive.extend(data);
    }

    fn archive(headers: &[Header]) -> Vec<u8> {
        let mut archive = vec![0; size_of::<ArchiveHeader>()];
        headers.iter().for_each(|&header| add(&mut archive, header));
        let header = ArchiveHeader {
            magic: ArchiveHeader::MAGIC,
            size: archive.len() as u32,
            num_processes: headers.len() as u32,
            reserved: 0,
        };
        archive[..size_of::<ArchiveHeader>()].copy_from_slice(bytemuck::bytes_of(&header));
        archive
    }

    /// Puts an archive into memory, like the start of the kernel does.
    fn place(archive: &[u8]) -> InitialProcesses {
        let memory = memory::get();
        let size = archive.len().next_multiple_of(PAGE_SIZE);
        let placement = Placement {
            pool: Pool::Application,
            direction: Direction::FromBack,
        };
        let start = memory
            .manager()
            .allocate_contiguous(size / PAGE_SIZE, 1, placement)
            .unwrap();
        memory.linear().write(start, archive);
        let limit = kernel::system_resource_limit();
        assert!(limit.reserve(Resource::PhysicalMemory, size as i64));
        let processes = InitialProcesses::new(memory.linear(), start, size);
        assert_eq!(processes.pages(), start..start + size);
        processes
    }

    fn used_memory() -> i64 {
        let limit = kernel::system_resource_limit();
        limit.accounts().current(Resource::PhysicalMemory)
    }

    fn free_sizes() -> [usize; 2] {
        [Pool::Application, Pool::System].map(|pool| memory::get().manager().pool_free_size(pool))
    }

    fn find(program_id: u64) -> KRef<Process> {
        ams_kern::process::initial_ids()
            .filter_map(Process::from_id)
            .find(|process| process.program().id == program_id)
            .expect("the process exists")
    }

    /// Checks that the process has all bytes of its segments, and that they have the
    /// right permissions.
    fn check_memory(process: &Process, header: &Header) {
        let table = process.page_table();
        let start = process.program().code_address;
        let read = |offset: usize| {
            let page = start + offset / PAGE_SIZE * PAGE_SIZE;
            let page = table.simulated_page(page, Access::Read).unwrap();
            page[offset % PAGE_SIZE].load(core::sync::atomic::Ordering::Relaxed)
        };
        for segment in &header.segments {
            let content = content(segment);
            for (offset, byte) in segment.range().zip(&content) {
                assert_eq!(read(offset), *byte, "{offset:#x}");
            }
            let end = segment.range().end;
            assert!((end..end.next_multiple_of(PAGE_SIZE)).all(|offset| read(offset) == 0));
        }
        assert!(header.bss().all(|offset| read(offset) == 0));

        let [code, constants, variables] = header.segments.map(|segment| segment.range());
        let end = header.size();
        for (offset, size, permission, state) in [
            (
                code.start,
                code.len().next_multiple_of(PAGE_SIZE),
                MemoryPermission::READ_EXECUTE,
                MemoryState::CODE,
            ),
            (
                constants.start,
                PAGE_SIZE,
                MemoryPermission::READ,
                MemoryState::CODE,
            ),
            (
                constants.start + PAGE_SIZE,
                variables.start - constants.start - PAGE_SIZE,
                MemoryPermission::empty(),
                MemoryState::CODE,
            ),
            (
                variables.start,
                end - variables.start,
                MemoryPermission::READ_WRITE,
                MemoryState::CODE_DATA,
            ),
        ] {
            if size == 0 {
                continue;
            }
            let info = table.query(start + offset).unwrap().user_info();
            assert_eq!(info.base_address, (start + offset).get());
            assert_eq!(info.size, size as u64);
            assert_eq!((info.permission, info.state), (permission, state));
        }
    }

    fn end(process: &Process) {
        process.terminate(0).unwrap();
        while process.state() != ProcessState::TERMINATED {
            let _ = process.reset();
            sync::wait(&[process.object()], Timeout::Forever).unwrap();
        }
    }

    #[test]
    fn processes_start_from_an_archive() {
        let simulation = Simulation::new(&NO_CALLS);
        simulation.test(|| {
            let packed = Flags::HAS_PACKED_CODE | Flags::HAS_PACKED_VARIABLES;
            let first = Header {
                flags: header().flags | packed.bits(),
                ..header()
            };
            let mut second = Header {
                program_id: 0x43,
                flags: Flags::USES_SECURE_MEMORY.bits(),
                bss_size: 0,
                ..header()
            };
            second.segments[1].attribute = 0x2000;
            let (used, [application, system]) = (used_memory(), free_sizes());
            let processes = place(&archive(&[first, second]));
            assert_eq!(processes.secure_memory_size(memory::get().linear()), 0x7000);
            processes.start();

            let first_size = 0x8000 + 0x4000;
            let second_size = 0x5000 + 0x2000;
            assert_eq!(used_memory() - used, first_size + second_size);
            let [application_now, system_now] = free_sizes();
            assert_eq!(application - application_now, first_size as usize);
            assert_eq!(system - system_now, second_size as usize);

            for (header, is_64_bit) in [(first, true), (second, false)] {
                let process = find(header.program_id);
                assert_eq!(process.program().name, *b"initial\0\0\0\0\0");
                assert_eq!(process.program().version, 3);
                assert_eq!(process.is_64_bit(), is_64_bit);
                assert_eq!(process.main_stack_size(), header.stack_size());
                assert_eq!(process.state(), ProcessState::RUNNING);
                check_memory(&process, &header);
                end(&process);
            }
        });
    }

    #[test]
    fn data_without_memory_is_ignored() {
        let simulation = Simulation::new(&NO_CALLS);
        simulation.test(|| {
            let mut first = header();
            first.segments[2].packed_size += 0x10;
            let second = Header {
                program_id: 0x43,
                ..header()
            };
            place(&archive(&[first, second])).start();
            for header in [first, second] {
                let process = find(header.program_id);
                check_memory(&process, &header);
                end(&process);
            }
        });
    }

    #[test]
    fn processes_do_not_need_a_large_block() {
        let simulation = Simulation::new(&NO_CALLS);
        simulation.test(|| {
            let header = Header {
                bss_size: 0x50_0000,
                ..header()
            };
            let manager = memory::get().manager();
            let num_pages = header.size() / PAGE_SIZE;
            let block = manager.allocate_contiguous(num_pages, 1, Pool::Application.into());
            assert_eq!(block, None);
            place(&archive(&[header])).start();
            let process = find(header.program_id);
            check_memory(&process, &header);
            end(&process);
        });
    }

    #[test]
    fn processes_can_have_pages_from_everywhere() {
        let simulation = Simulation::new(&NO_CALLS);
        simulation.test(|| {
            let packed =
                Flags::HAS_PACKED_CODE | Flags::HAS_PACKED_CONSTANTS | Flags::HAS_PACKED_VARIABLES;
            let mut header = Header {
                flags: header().flags | packed.bits(),
                bss_address: 0x8800,
                ..header()
            };
            header.segments[1].size = 0xF00;
            header.segments[2].size = 0x4321;
            header.segments[1].packed_size = 0xF00;
            header.segments[2].packed_size = 0x4321;
            let processes = place(&archive(&[header]));

            let manager = memory::get().manager();
            let mut pages: Vec<_> =
                core::iter::from_fn(|| manager.allocate_contiguous(1, 1, Pool::Application.into()))
                    .collect();
            pages.sort_unstable();
            let close = |start: usize| {
                let pages = pages[start..].iter().step_by(2);
                pages.for_each(|&page| manager.close(page, 1));
            };
            close(0);

            processes.start();
            let process = find(header.program_id);
            check_memory(&process, &header);
            end(&process);
            close(1);
        });
    }

    #[test]
    fn processes_choose_their_core() {
        let simulation = Simulation::new(&NO_CALLS);
        simulation.test(|| {
            let header = Header {
                ideal_core: 2,
                ..header()
            };
            let memory = memory::get();
            let processes = place(&archive(&[header]));
            let (header, data) = processes.processes(memory.linear()).next().unwrap();
            let process = header.create(memory, data);
            assert_eq!(process.ideal_core(), 2);
            assert_eq!(process.state(), ProcessState::CREATED);
        });
    }

    #[test]
    fn processes_have_random_addresses() {
        let random = Random::new(|buffer| buffer.fill(7));
        random.initialize();
        for (flags, firmware, expected) in [
            (0, TargetFirmware::V18_0_0, 0x20_0000..0x4000_0000),
            (0x18, TargetFirmware::V18_0_0, 0x800_0000..0x80_0000_0000),
            (0x18, TargetFirmware::V1_0_0, 0x800_0000..0x8000_0000),
        ] {
            let header = Header { flags, ..header() };
            let mut starts = Vec::new();
            for _ in 0..8000 {
                let parameter = header.parameter(firmware, &random);
                assert!(parameter.code_address.is_multiple_of(CODE_ALIGNMENT as u64));
                assert_eq!(parameter.code_num_pages, 8);
                starts.push(parameter.code_address);
            }
            let (first, last) = (starts.iter().min().unwrap(), starts.iter().max().unwrap());
            if flags == 0 || firmware == TargetFirmware::V1_0_0 {
                assert_eq!(*first, expected.start);
                assert_eq!(*last, expected.end - CODE_ALIGNMENT as u64);
            } else {
                assert!(expected.start <= *first && *last < expected.end);
                assert!(last - first > expected.end / 2);
            }
        }
    }

    #[test]
    fn mistakes_in_a_process_stop_the_kernel() {
        let changes: [fn(&mut Header); 8] = [
            |header| header.segments[0].address = 0x1000,
            |header| header.segments[1].address = 0x2800,
            |header| header.segments[1].address = 0x1000,
            |header| header.segments[1].size = 0x2001,
            |header| header.segments[2].address = 0x2000,
            |header| header.bss_address = 0x4FFF,
            |header| header.segments[2].size = u32::MAX,
            |header| header.flags &= !Flags::IS_64_BIT.bits(),
        ];
        header().check();
        for (index, change) in changes.into_iter().enumerate() {
            let mut header = header();
            change(&mut header);
            assert!(panics(|| header.check()), "{index}");
        }
    }

    #[test]
    fn archives_contain_all_of_their_processes() {
        let simulation = Simulation::new(&NO_CALLS);
        simulation.test(|| {
            let linear = memory::get().linear();
            let good = archive(&[header(), header()]);
            let start = place(&good).pages().start;
            let size = good.len().next_multiple_of(PAGE_SIZE);
            assert_eq!(
                InitialProcesses::new(linear, start, size)
                    .processes(linear)
                    .count(),
                2
            );
            assert!(panics(|| {
                InitialProcesses::new(linear, start, size + PAGE_SIZE);
            }));

            let is_invalid = |change: fn(&mut Vec<u8>)| {
                let mut bytes = good.clone();
                change(&mut bytes);
                linear.write(start, &bytes);
                panics(|| {
                    let processes = InitialProcesses::new(linear, start, size);
                    processes.processes(linear).for_each(drop);
                })
            };
            assert!(is_invalid(|bytes| bytes[0] = b'J'));
            assert!(is_invalid(|bytes| bytes[0x10] = b'J'));
            assert!(is_invalid(|bytes| bytes[8] = 3));
            // The archive ends one byte too early.
            assert!(is_invalid(|bytes| bytes[4] -= 1));
            linear.write(start, &good);
            memory::get().manager().close(start, size / PAGE_SIZE);
        });
    }
}
