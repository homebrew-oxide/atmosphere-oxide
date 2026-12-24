// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The part of the memory controller that translates the addresses of devices.
//!
//! An address space has a directory for each 4 GB. A directory divides them into
//! sections of 4 MB, which are either one block of memory or have a table for their
//! pages. The controller knows directories by a number, and the register of a device
//! has the numbers of its directories.

use core::iter;
use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering::Relaxed;

use ams_kern_base::cache;
use ams_kern_base::mutex::{LightMutex, LightMutexGuard};
use ams_kern_base::secure_monitor::MemoryControllerRegister;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_memory::device_space::DeviceTable;
use ams_kern_memory::memory::KernelMemory;
use ams_kern_memory::resource::SystemResource;
use ams_kern_memory::tables::{MemoryRange, Table};
use ams_reg::Register;
use ams_results::{Error, Result, svc};
use ams_svc::{DeviceName, MemoryPermission};
use ams_tegra::mc::{self, Mc};

use crate::memory;

/// The size of physical addresses and those of devices.
#[doc(alias = "PhysicalAddressBits", alias = "DeviceVirtualAddressBits")]
const ADDRESS_BITS: u32 = 34;

#[doc(alias = "DeviceRegionSize")]
const DIRECTORY_SIZE: u64 = 1 << 32;

/// The size of the largest block that one entry can translate.
#[doc(alias = "DeviceLargePageSize")]
const SECTION_SIZE: usize = 1 << 22;

#[doc(alias = "TableCount")]
const MAX_DIRECTORIES: usize = ((1 << ADDRESS_BITS) / DIRECTORY_SIZE) as usize;

const NUM_ENTRIES: usize = PAGE_SIZE / size_of::<u32>();
const PAGES_PER_SECTION: usize = SECTION_SIZE / PAGE_SIZE;

/// How many entries the controller reads at once.
const ENTRIES_PER_LINE: usize = 4;

/// The number of a directory.
#[doc(alias = "Asid")]
type Number = u8;

#[doc(alias = "AsidCount")]
const NUM_NUMBERS: Number = 0x80;

/// The directory without any memory, for devices that nobody uses. The numbers
/// before it are reserved.
const NO_MEMORY: Number = 4;

/// The bit in the register of a device that turns the translation on.
const IS_TRANSLATED: u32 = 1 << 31;

/// Where the directories of a device are chosen.
struct Device {
    register: MemoryControllerRegister,
    /// Whether the device has addresses above 4 GB, and so more than one directory.
    #[doc(alias = "IsHsSupported")]
    is_wide: bool,
}

const fn register(register: Register<Mc>) -> MemoryControllerRegister {
    MemoryControllerRegister::new(register.offset() as u16)
}

const fn wide(asid: Register<Mc>) -> Device {
    Device {
        register: register(asid),
        is_wide: true,
    }
}

const fn narrow(asid: Register<Mc>) -> Device {
    Device {
        register: register(asid),
        is_wide: false,
    }
}

/// The devices in the order of [`DeviceName`].
#[doc(alias = "DeviceAsidRegisterOffsets")]
static DEVICES: [Device; DeviceName::COUNT] = [
    wide(mc::SMMU_AFI_ASID),
    narrow(mc::SMMU_AVPC_ASID),
    wide(mc::SMMU_DC_ASID),
    wide(mc::SMMU_DCB_ASID),
    narrow(mc::SMMU_HC_ASID),
    wide(mc::SMMU_HDA_ASID),
    wide(mc::SMMU_ISP2_ASID),
    narrow(mc::SMMU_MSENC_NVENC_ASID),
    narrow(mc::SMMU_NV_ASID),
    narrow(mc::SMMU_NV2_ASID),
    narrow(mc::SMMU_PPCS_ASID),
    wide(mc::SMMU_SATA_ASID),
    wide(mc::SMMU_VI_ASID),
    narrow(mc::SMMU_VIC_ASID),
    wide(mc::SMMU_XUSB_HOST_ASID),
    wide(mc::SMMU_XUSB_DEV_ASID),
    wide(mc::SMMU_TSEC_ASID),
    narrow(mc::SMMU_PPCS1_ASID),
    wide(mc::SMMU_DC1_ASID),
    wide(mc::SMMU_SDMMC1A_ASID),
    wide(mc::SMMU_SDMMC2A_ASID),
    wide(mc::SMMU_SDMMC3A_ASID),
    wide(mc::SMMU_SDMMC4A_ASID),
    wide(mc::SMMU_ISP2B_ASID),
    wide(mc::SMMU_GPU_ASID),
    wide(mc::SMMU_GPUB_ASID),
    narrow(mc::SMMU_PPCS2_ASID),
    narrow(mc::SMMU_NVDEC_ASID),
    narrow(mc::SMMU_APE_ASID),
    narrow(mc::SMMU_SE_ASID),
    narrow(mc::SMMU_NVJPG_ASID),
    narrow(mc::SMMU_HC1_ASID),
    narrow(mc::SMMU_SE1_ASID),
    wide(mc::SMMU_AXIAP_ASID),
    wide(mc::SMMU_ETR_ASID),
    wide(mc::SMMU_TSECB_ASID),
    wide(mc::SMMU_TSEC1_ASID),
    wide(mc::SMMU_TSECB1_ASID),
    narrow(mc::SMMU_NVDEC1_ASID),
];

fn find_device(name: DeviceName) -> Result<&'static Device> {
    DEVICES.get(name.0 as usize).ok_or(svc::NOT_FOUND)
}

impl Device {
    /// Returns the content of the register for some directories.
    fn value(&self, numbers: [Number; MAX_DIRECTORIES]) -> u32 {
        let numbers = if self.is_wide {
            u32::from_le_bytes(numbers)
        } else {
            u32::from(numbers[0])
        };
        IS_TRANSLATED | numbers
    }
}

/// An entry of a directory or a table.
#[derive(Clone, Copy, PartialEq, Eq)]
#[doc(alias = "PageDirectoryEntry", alias = "PageTableEntry")]
struct Entry(u32);

impl Entry {
    const VACANT: Self = Self(0);

    /// Directories have this for tables, and tables for all pages.
    const HAS_TABLE: u32 = 1 << 28;
    const NON_SECURE: u32 = 1 << 29;
    const WRITABLE: u32 = 1 << 30;
    const READABLE: u32 = 1 << 31;
    const ACCESS: u32 = Self::READABLE | Self::WRITABLE | Self::NON_SECURE;

    fn new(address: PhysicalAddress, attributes: u32) -> Self {
        assert!(address.get() >> ADDRESS_BITS == 0);
        Self((address.get() / PAGE_SIZE as u64) as u32 | attributes)
    }

    fn load(slot: &AtomicU32) -> Self {
        Self(slot.load(Relaxed))
    }

    fn address(self) -> PhysicalAddress {
        PhysicalAddress::new((u64::from(self.0) * PAGE_SIZE as u64) & ((1 << ADDRESS_BITS) - 1))
    }

    fn is_valid(self) -> bool {
        self.0 & (Self::READABLE | Self::WRITABLE) != 0
    }

    fn has_table(self) -> bool {
        self.0 & Self::HAS_TABLE != 0
    }

    #[doc(alias = "GetAttributes")]
    fn access(self) -> u32 {
        self.0 & Self::ACCESS
    }

    /// Returns the same address without access to it.
    #[doc(alias = "InvalidateAttributes")]
    fn without_access(self) -> Self {
        Self(self.0 & !(Self::READABLE | Self::WRITABLE))
    }
}

/// What all address spaces share.
struct Controller {
    /// One bit for each number.
    used: u128,
    #[doc(alias = "g_reserved_table_phys_addr")]
    empty: PhysicalAddress,
    /// What the registers had before the console went to sleep.
    saved: SavedRegisters,
}

struct SavedRegisters {
    #[doc(alias = "g_saved_page_tables")]
    directories: [u32; NUM_NUMBERS as usize],
    #[doc(alias = "g_saved_asid_registers")]
    devices: [u32; DeviceName::COUNT],
}

#[doc(alias = "g_lock", alias = "KDeviceAsidManager")]
static CONTROLLER: LightMutex<Controller> = LightMutex::new(Controller {
    used: (1 << (NO_MEMORY + 1)) - 1,
    empty: PhysicalAddress::NULL,
    saved: SavedRegisters {
        directories: [0; NUM_NUMBERS as usize],
        devices: [0; DeviceName::COUNT],
    },
});

const CONFIG: MemoryControllerRegister = register(mc::SMMU_CONFIG);
const ENABLED: u32 = 1;

/// Chooses the directory that [`DIRECTORY`] is about.
const NUMBER: MemoryControllerRegister = register(mc::SMMU_PTB_ASID);
const DIRECTORY: MemoryControllerRegister = register(mc::SMMU_PTB_DATA);

impl Controller {
    /// Waits until the controller has seen all writes.
    #[doc(alias = "SmmuSynchronizationBarrier")]
    fn synchronize(&self) {
        CONFIG.read();
    }

    /// Forgets the line with an entry of a directory or table.
    #[doc(alias = "InvalidatePtc")]
    fn forget_line(&mut self, entry: PhysicalAddress) {
        const HIGH: MemoryControllerRegister = register(mc::SMMU_PTC_FLUSH_1);
        const LOW: MemoryControllerRegister = register(mc::SMMU_PTC_FLUSH_0);
        const ONE_LINE: u32 = 1;
        let address = entry.get();
        // SAFETY: The controller only reads the entries again.
        unsafe { HIGH.write((address >> 32) as u32) };
        // SAFETY: As above.
        unsafe { LOW.write(address as u32 & !0xF | ONE_LINE) };
    }

    /// Forgets all entries.
    #[doc(alias = "InvalidatePtc")]
    fn forget_lines(&mut self) {
        const LOW: MemoryControllerRegister = register(mc::SMMU_PTC_FLUSH_0);
        // SAFETY: The controller only reads the entries again.
        unsafe { LOW.write(0) };
    }

    #[doc(alias = "InvalidateTlb")]
    fn forget_translations(&mut self, which: Translations) {
        const FLUSH: MemoryControllerRegister = register(mc::SMMU_TLB_FLUSH);
        const ONE_DIRECTORY: u32 = 1 << 31;
        const ONE_SECTION: u32 = 2;
        let of = |number| ONE_DIRECTORY | u32::from(number) << 24;
        let value = match which {
            Translations::All => 0,
            Translations::Directory(number) => of(number),
            Translations::Section(number, address) => {
                let section = address as u32 & !(SECTION_SIZE as u32 - 1);
                of(number) | (section / PAGE_SIZE as u32) | ONE_SECTION
            }
        };
        // SAFETY: The controller only translates the addresses again.
        unsafe { FLUSH.write(value) };
    }

    /// Forgets everything that it has read from the memory.
    fn forget_all(&mut self) {
        self.forget_lines();
        self.forget_translations(Translations::All);
        self.synchronize();
    }

    fn select(&mut self, number: Number) {
        // SAFETY: This only selects what the next register means.
        unsafe { NUMBER.write(u32::from(number)) };
    }

    /// Changes the directory behind a number.
    ///
    /// # Safety
    ///
    /// `page` must be a directory that stays as long as the number has it.
    #[doc(alias = "SetTable")]
    unsafe fn set_directory(&mut self, number: Number, page: PhysicalAddress) {
        self.select(number);
        // SAFETY: The caller promises that this is a directory.
        unsafe { DIRECTORY.write(Entry::new(page, Entry::ACCESS).0) };
        self.synchronize();
        self.forget_lines();
        self.forget_translations(Translations::Directory(number));
        self.synchronize();
    }

    #[doc(alias = "Reserve")]
    fn take_number(&mut self) -> Option<Number> {
        let number = self.used.trailing_ones() as Number;
        if number == NUM_NUMBERS {
            return None;
        }
        self.used |= 1 << number;
        Some(number)
    }

    /// Changes what a device can use.
    fn write_device(&mut self, device: &Device, value: u32) {
        // SAFETY: Every directory only has memory that is open for its devices, or
        // none.
        unsafe { device.register.write(value) };
        self.synchronize();
    }
}

/// Which results of translations to forget.
#[derive(Clone, Copy)]
#[doc(alias = "TlbFlushVaMatch")]
enum Translations {
    All,
    Directory(Number),
    /// The section with an address.
    Section(Number, u64),
}

/// Takes the access to memory from all devices, and lets the kernel decide about it
/// from now on. The first core calls this when the page tables are ready.
///
/// # Panics
///
/// Panics if there is no memory for a page table.
#[doc(alias = "KDevicePageTable::Initialize")]
pub fn initialize() {
    const STATUS: MemoryControllerRegister = register(mc::INTSTATUS);

    let empty = new_page(memory::get()).expect("there is memory for a page table");
    let mut controller = CONTROLLER.lock();
    controller.empty = empty;
    for number in 0..NUM_NUMBERS {
        // SAFETY: The page has no entries, and nothing ever frees it.
        unsafe { controller.set_directory(number, empty) };
    }
    for device in &DEVICES {
        controller.write_device(device, device.value([NO_MEMORY; MAX_DIRECTORIES]));
    }
    controller.forget_all();
    // SAFETY: This only clears the old errors.
    unsafe { STATUS.write(STATUS.read()) };
    // SAFETY: No device can use any memory yet.
    unsafe { CONFIG.write(ENABLED) };
    controller.synchronize();
}

/// The controller while the console sleeps. No address space can change what
/// devices see until this is dropped.
pub(crate) struct Asleep(LightMutexGuard<'static, Controller>);

/// Saves what the controller forgets when it loses its power.
#[doc(alias = "KDevicePageTable::Lock", alias = "KDevicePageTable::Sleep")]
pub(crate) fn sleep() -> Asleep {
    let mut guard = CONTROLLER.lock();
    let controller = &mut *guard;
    for number in 0..NUM_NUMBERS {
        controller.select(number);
        controller.synchronize();
        controller.saved.directories[usize::from(number)] = DIRECTORY.read();
    }
    for (saved, device) in controller.saved.devices.iter_mut().zip(&DEVICES) {
        *saved = device.register.read();
    }
    Asleep(guard)
}

impl Asleep {
    /// Gives the controller its registers back. No device can run before this.
    #[doc(alias = "KDevicePageTable::Wakeup")]
    pub(crate) fn wake_up(&mut self) {
        let controller = &mut *self.0;
        controller.forget_all();
        // SAFETY: Without power, no device has started to use memory.
        unsafe { CONFIG.write(0) };
        for number in 0..NUM_NUMBERS {
            controller.select(number);
            controller.synchronize();
            // SAFETY: `sleep` has found this directory, and has kept it since then.
            unsafe { DIRECTORY.write(controller.saved.directories[usize::from(number)]) };
        }
        controller.synchronize();
        for (index, device) in DEVICES.iter().enumerate() {
            controller.write_device(device, controller.saved.devices[index]);
        }
        controller.forget_all();
        // SAFETY: Every device has its directories again.
        unsafe { CONFIG.write(ENABLED) };
        controller.synchronize();
    }
}

/// Takes a page of zeros for a directory or a table.
fn new_page(memory: &'static KernelMemory) -> Option<PhysicalAddress> {
    let page = SystemResource::System(memory).allocate_table()?;
    cache::store(memory.linear().virtual_address(page), PAGE_SIZE);
    Some(page)
}

/// The part of a range that is in one section.
#[derive(Clone, Copy)]
struct Part {
    address: u64,
    num_pages: usize,
}

impl Part {
    /// Splits a range of addresses.
    fn of(address: u64, size: u64) -> impl Iterator<Item = Self> {
        debug_assert!(address + size <= 1 << ADDRESS_BITS);
        let mut num_pages = (size / PAGE_SIZE as u64) as usize;
        let mut address = address;
        iter::from_fn(move || {
            let part = Self { address, num_pages };
            let count = num_pages.min(PAGES_PER_SECTION - part.first_page());
            address += (count * PAGE_SIZE) as u64;
            num_pages -= count;
            (count != 0).then_some(Self {
                num_pages: count,
                ..part
            })
        })
    }

    fn directory(self) -> usize {
        (self.address / DIRECTORY_SIZE) as usize
    }

    /// Returns the index of the section in its directory.
    fn section(self) -> usize {
        (self.address % DIRECTORY_SIZE) as usize / SECTION_SIZE
    }

    fn first_page(self) -> usize {
        self.address as usize % SECTION_SIZE / PAGE_SIZE
    }

    fn is_whole_section(self) -> bool {
        self.num_pages == PAGES_PER_SECTION
    }
}

#[derive(Clone, Copy, Debug)]
struct Directory {
    page: PhysicalAddress,
    number: Number,
}

/// The entries of one address space.
#[derive(Debug)]
#[doc(alias = "KDevicePageTable")]
pub struct SmmuTable {
    memory: &'static KernelMemory,
    directories: [Option<Directory>; MAX_DIRECTORIES],
    /// One bit for each device.
    attached: u64,
}

impl SmmuTable {
    /// Creates the entries for a range of addresses.
    pub fn new(start: u64, size: u64) -> Result<Self> {
        let last = size.checked_sub(1).and_then(|size| start.checked_add(size));
        let last = last.filter(|last| last >> ADDRESS_BITS == 0);
        let last = last.ok_or(svc::INVALID_MEMORY_REGION)?;
        let mut table = Self {
            memory: memory::get(),
            directories: [None; MAX_DIRECTORIES],
            attached: 0,
        };
        let first = (start / DIRECTORY_SIZE) as usize;
        for index in first..=(last / DIRECTORY_SIZE) as usize {
            table.directories[index] = Some(table.new_directory()?);
        }
        Ok(table)
    }

    fn new_directory(&self) -> Result<Directory> {
        let page = new_page(self.memory).ok_or(svc::OUT_OF_MEMORY)?;
        let mut controller = CONTROLLER.lock();
        let Some(number) = controller.take_number() else {
            drop(controller);
            self.resource().free_table(page);
            return Err(svc::OUT_OF_RESOURCE);
        };
        // SAFETY: The page has no entries, and `drop` removes it before it is freed.
        unsafe { controller.set_directory(number, page) };
        Ok(Directory { page, number })
    }

    fn resource(&self) -> SystemResource {
        SystemResource::System(self.memory)
    }

    fn numbers(&self) -> [Number; MAX_DIRECTORIES] {
        self.directories
            .map(|directory| directory.map_or(NO_MEMORY, |directory| directory.number))
    }

    fn is_attached(&self, device: DeviceName) -> bool {
        self.attached & 1 << device.0 != 0
    }

    /// Returns the entries of a directory or a table.
    fn entries(&self, page: PhysicalAddress) -> &'static [AtomicU32] {
        self.memory.linear().words(page, NUM_ENTRIES)
    }

    /// Returns the entries for the pages of a part, whose section has a table.
    fn page_entries(&self, table: PhysicalAddress, part: Part) -> &'static [AtomicU32] {
        &self.entries(table)[part.first_page()..][..part.num_pages]
    }

    fn section_entry(&self, part: Part) -> Entry {
        let directory = self.directories[part.directory()];
        directory.map_or(Entry::VACANT, |directory| {
            Entry::load(&self.entries(directory.page)[part.section()])
        })
    }

    /// Lets the controller see new entries, which are in one section.
    fn publish(&self, number: Number, part: Part, start: PhysicalAddress, count: usize) {
        const LINE_SIZE: usize = ENTRIES_PER_LINE * size_of::<u32>();
        let size = count * size_of::<u32>();
        cache::store(self.memory.linear().virtual_address(start), size);
        let mut controller = CONTROLLER.lock();
        let mut line = start.align_down(LINE_SIZE);
        while line < start + size {
            controller.forget_line(line);
            line += LINE_SIZE;
        }
        controller.forget_translations(Translations::Section(number, part.address));
        controller.synchronize();
    }

    fn set_section(&self, directory: Directory, part: Part, entry: Entry) {
        let index = part.section();
        self.entries(directory.page)[index].store(entry.0, Relaxed);
        let start = directory.page + index * size_of::<u32>();
        self.publish(directory.number, part, start, 1);
    }

    fn publish_pages(&self, directory: Directory, part: Part, table: PhysicalAddress) {
        let start = table + part.first_page() * size_of::<u32>();
        self.publish(directory.number, part, start, part.num_pages);
    }

    /// Returns the entries behind a range of addresses, with the size of each.
    fn mapped(&self, address: u64, size: usize) -> impl Iterator<Item = (Entry, usize)> {
        Part::of(address, size as u64).flat_map(|part| {
            let entry = self.section_entry(part);
            let pages = entry.has_table().then(|| {
                let pages = self.page_entries(entry.address(), part).iter();
                pages.map(|slot| (Entry::load(slot), PAGE_SIZE))
            });
            let block = pages.is_none().then_some((entry, SECTION_SIZE));
            pages.into_iter().flatten().chain(block)
        })
    }

    /// Maps memory at free addresses. After an error, a part can be mapped.
    #[doc(alias = "MapDevicePage")]
    fn map_range(&self, range: &MemoryRange, device_address: u64, access: u32) -> Result<()> {
        let size = range.size();
        if (range.start() + (size - 1)).get() >> ADDRESS_BITS != 0 {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        let memory = self.memory;
        let resource = self.resource();
        for part in Part::of(device_address, size as u64) {
            let start = range.start() + (part.address - device_address) as usize;
            let directory = self.directories[part.directory()];
            let directory = directory.expect("the address space has a directory");
            let mut section = self.section_entry(part);
            if !section.has_table() {
                assert!(!section.is_valid(), "the address is free");
                if part.is_whole_section() && start.is_aligned(SECTION_SIZE) {
                    memory.manager().open(start, part.num_pages);
                    self.set_section(directory, part, Entry::new(start, access));
                    continue;
                }
                let table = new_page(memory).ok_or(svc::OUT_OF_MEMORY)?;
                section = Entry::new(table, Entry::ACCESS | Entry::HAS_TABLE);
                self.set_section(directory, part, section);
            }

            let table = section.address();
            memory.manager().open(start, part.num_pages);
            resource
                .tables()
                .open(memory.linear(), table, part.num_pages as u16);
            for (index, slot) in self.page_entries(table, part).iter().enumerate() {
                let page = Entry::new(start + index * PAGE_SIZE, access | Entry::HAS_TABLE);
                let old = Entry(slot.swap(page.0, Relaxed));
                assert!(!old.is_valid(), "the address is free");
            }
            self.publish_pages(directory, part, table);
        }
        Ok(())
    }

    /// Removes everything in a range of addresses.
    #[doc(alias = "UnmapImpl")]
    fn unmap_range(&self, address: u64, size: u64) {
        for part in Part::of(address, size) {
            let Some(directory) = self.directories[part.directory()] else {
                continue;
            };
            let section = self.section_entry(part);
            if !section.is_valid() {
                continue;
            }
            if section.has_table() {
                self.unmap_pages(directory, part, section.address());
            } else {
                assert!(part.is_whole_section(), "only whole entries are unmapped");
                self.set_section(directory, part, Entry::VACANT);
                self.memory
                    .manager()
                    .close(section.address(), PAGES_PER_SECTION);
            }
        }
    }

    /// Removes pages of one section, and its table with the last one.
    fn unmap_pages(&self, directory: Directory, part: Part, table: PhysicalAddress) {
        let slots = self.page_entries(table, part);
        let mut num_pages = 0;
        for slot in slots {
            let entry = Entry::load(slot);
            slot.store(entry.without_access().0, Relaxed);
            num_pages += u16::from(entry.is_valid());
        }
        self.publish_pages(directory, part, table);

        // No device can use the pages anymore, so their references can go.
        let take_entry = |slot: &AtomicU32| Entry(slot.swap(Entry::VACANT.0, Relaxed));
        let mut entries = slots.iter().map(take_entry).peekable();
        while let Some(first) = entries.next() {
            if first == Entry::VACANT {
                continue;
            }
            let start = first.address();
            let mut count = 1;
            let is_next = |entry: &Entry, count| {
                *entry != Entry::VACANT && entry.address() == start + count * PAGE_SIZE
            };
            while entries.next_if(|entry| is_next(entry, count)).is_some() {
                count += 1;
            }
            self.memory.manager().close(start, count);
        }

        let resource = self.resource();
        let linear = self.memory.linear();
        if resource.tables().close(linear, table, num_pages) {
            self.set_section(directory, part, Entry::VACANT);
            resource.free_table(table);
        }
    }

    /// Returns an error if a range of a process is not the memory behind a range of
    /// addresses.
    #[doc(alias = "Compare")]
    fn expect_same(
        &self,
        table: &Table,
        address: ProcessAddress,
        size: usize,
        device_address: u64,
    ) -> Result<()> {
        let open = |offset| table.open_range_for_device_unmap(address + offset, size - offset);
        let mut range = open(0)?;
        let mut end = range.size();
        let mut offset = 0;
        let mut access = None;
        for (entry, entry_size) in self.mapped(device_address, size) {
            if offset == end {
                range = open(offset)?;
                end += range.size();
            }
            let is_whole = (device_address + offset as u64).is_multiple_of(entry_size as u64)
                && entry_size <= end - offset;
            let start = range.start() + (offset + range.size() - end);
            if !entry.is_valid()
                || !is_whole
                || entry.address() != start
                || *access.get_or_insert(entry.access()) != entry.access()
            {
                return Err(svc::INVALID_CURRENT_MEMORY);
            }
            offset += entry_size;
        }
        Ok(())
    }
}

impl DeviceTable for SmmuTable {
    fn attach(&mut self, name: DeviceName, start: u64, size: u64) -> Result<(), Error> {
        let device = find_device(name)?;
        if self.is_attached(name) {
            return Err(svc::BUSY);
        }
        if start + (size - 1) >= DIRECTORY_SIZE && !device.is_wide {
            return Err(svc::INVALID_COMBINATION);
        }
        let old = device.value([NO_MEMORY; MAX_DIRECTORIES]);
        let new = device.value(self.numbers());
        let mut controller = CONTROLLER.lock();
        if device.register.read() | IS_TRANSLATED != old {
            return Err(svc::BUSY);
        }
        controller.write_device(device, new);
        if device.register.read() != new {
            controller.write_device(device, old);
            return Err(svc::NOT_FOUND);
        }
        self.attached |= 1 << name.0;
        Ok(())
    }

    fn detach(&mut self, name: DeviceName) -> Result<(), Error> {
        let device = find_device(name)?;
        if !self.is_attached(name) {
            return Err(svc::INVALID_STATE);
        }
        let value = device.value([NO_MEMORY; MAX_DIRECTORIES]);
        CONTROLLER.lock().write_device(device, value);
        self.attached &= !(1 << name.0);
        Ok(())
    }

    fn map(
        &mut self,
        table: &Table,
        address: ProcessAddress,
        size: usize,
        device_address: u64,
        permission: MemoryPermission,
        is_aligned: bool,
    ) -> Result<(), Error> {
        let mut access = 0;
        for (allowed, bit) in [
            (MemoryPermission::READ, Entry::READABLE),
            (MemoryPermission::WRITE, Entry::WRITABLE),
        ] {
            if permission.contains(allowed) {
                access |= bit;
            }
        }
        assert_ne!(access, 0, "the device needs some access");
        access |= Entry::NON_SECURE;

        let mut mapped = self.mapped(device_address, size);
        if mapped.any(|(entry, _)| entry.is_valid()) {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        let mut offset = 0;
        while offset < size {
            let (from, rest) = (address + offset, size - offset);
            table
                .open_range_for_device_map(from, rest, permission, is_aligned)
                .and_then(|range| {
                    self.map_range(&range, device_address + offset as u64, access)?;
                    offset += range.size();
                    Ok(())
                })
                .inspect_err(|_| self.unmap_range(device_address, size as u64))?;
        }
        Ok(())
    }

    fn unmap(
        &mut self,
        table: &Table,
        address: ProcessAddress,
        size: usize,
        device_address: u64,
    ) -> Result<(), Error> {
        self.expect_same(table, address, size, device_address)
            .map_err(|_| svc::INVALID_CURRENT_MEMORY)?;
        self.unmap_range(device_address, size as u64);
        Ok(())
    }

    fn undo_map(&mut self, device_address: u64, size: usize) {
        self.unmap_range(device_address, size as u64);
    }
}

impl Drop for SmmuTable {
    #[doc(alias = "KDevicePageTable::Finalize")]
    fn drop(&mut self) {
        for (index, device) in DEVICES.iter().enumerate() {
            if self.attached & 1 << index != 0 {
                let value = device.value([NO_MEMORY; MAX_DIRECTORIES]);
                CONTROLLER.lock().write_device(device, value);
            }
        }
        self.unmap_range(0, 1 << ADDRESS_BITS);
        for Directory { page, number } in self.directories.into_iter().flatten() {
            let mut controller = CONTROLLER.lock();
            let empty = controller.empty;
            // SAFETY: The page has no entries, and nothing ever frees it.
            unsafe { controller.set_directory(number, empty) };
            controller.used &= !(1 << number);
            drop(controller);
            self.resource().free_table(page);
        }
    }
}
