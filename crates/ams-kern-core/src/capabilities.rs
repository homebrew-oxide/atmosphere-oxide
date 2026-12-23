// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What a process may do, as the descriptors in its program file say.
//!
//! Each descriptor is a word. The number of ones at its low end is the type, and
//! after a zero follow the values.

use ams_results::{Result, svc};
use ams_svc::{KernelVersion, SvcId};

use crate::address::{PAGE_SIZE, PhysicalAddress};
use crate::cpu::{CoreMask, NUM_VIRTUAL_CORES};
use crate::memory::Permission;

/// A set of supervisor calls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[doc(alias = "SvcAccessFlagSet")]
pub struct SvcSet([u64; Self::CAPACITY / 64]);

impl SvcSet {
    /// The number of calls that a set can name.
    pub const CAPACITY: usize = 0xC0;
    pub const EMPTY: Self = Self([0; Self::CAPACITY / 64]);

    /// Returns whether the set has a call with this number. No set has calls that
    /// it cannot name.
    pub const fn contains(&self, id: u32) -> bool {
        let id = id as usize;
        id < Self::CAPACITY && self.0[id / 64] & 1 << (id % 64) != 0
    }

    pub const fn set(&mut self, id: SvcId, is_allowed: bool) {
        self.set_raw(id as usize, is_allowed);
    }

    const fn set_raw(&mut self, id: usize, is_allowed: bool) {
        let bit = 1 << (id % 64);
        if is_allowed {
            self.0[id / 64] |= bit;
        } else {
            self.0[id / 64] &= !bit;
        }
    }

    pub const fn to_words(self) -> [u64; Self::CAPACITY / 64] {
        self.0
    }

    pub const fn from_words(words: [u64; Self::CAPACITY / 64]) -> Self {
        Self(words)
    }
}

/// Physical memory that descriptors can name without an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "RegionType")]
pub enum NamedRegion {
    OnMemoryBootImage,
    #[doc(alias = "DTB")]
    DeviceTree,
}

/// What descriptors refer to outside of the process.
pub trait Environment {
    /// Maps the registers of a device.
    fn map_io(&mut self, address: PhysicalAddress, size: usize, permission: Permission) -> Result;

    /// Maps memory that is not managed by the kernel.
    fn map_static(
        &mut self,
        address: PhysicalAddress,
        size: usize,
        permission: Permission,
    ) -> Result;

    fn map_region(&mut self, region: NamedRegion, permission: Permission) -> Result;

    /// Returns whether the interrupt controller has an interrupt.
    fn is_interrupt_defined(&self, id: u32) -> bool;
}

/// How much a process may debug others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DebugPermission {
    #[default]
    None,
    #[doc(alias = "AllowDebug")]
    Allow,
    #[doc(alias = "ForceDebugProd")]
    ForceProduction,
    #[doc(alias = "ForceDebug")]
    Force,
}

const NUM_INTERRUPTS: usize = 0x400;
const NO_INTERRUPT: u32 = 0x3FF;

/// The end of the physical addresses that a process can ask for.
const PHYSICAL_ADDRESS_END: u64 = 1 << 36;

/// The rights and settings of a process.
#[derive(Clone, Debug)]
#[doc(alias = "KCapabilities")]
pub struct Capabilities {
    calls: SvcSet,
    interrupts: [u32; NUM_INTERRUPTS / 32],
    core_mask: u64,
    physical_core_mask: CoreMask,
    priority_mask: u64,
    debug: DebugPermission,
    handle_table_size: u32,
    kernel_version: KernelVersion,
    program_type: u32,
}

/// The types of descriptors, by the number of ones.
mod kind {
    pub const INVALID: u32 = 0;
    pub const CORE_PRIORITY: u32 = 3;
    pub const SYSCALL_MASK: u32 = 4;
    pub const MAP_RANGE: u32 = 6;
    pub const MAP_IO_PAGE: u32 = 7;
    pub const MAP_REGION: u32 = 10;
    pub const INTERRUPT_PAIR: u32 = 11;
    pub const PROGRAM_TYPE: u32 = 13;
    pub const KERNEL_VERSION: u32 = 14;
    pub const HANDLE_TABLE: u32 = 15;
    pub const DEBUG_FLAGS: u32 = 16;
    pub const PADDING: u32 = 32;
}

/// The values of a descriptor, from the low end.
struct Fields(u32);

impl Fields {
    fn of(word: u32) -> Self {
        Self(word >> (word.trailing_ones() + 1))
    }

    fn take(&mut self, bits: u32) -> u32 {
        let value = self.0 & ((1 << bits) - 1);
        self.0 >>= bits;
        value
    }

    fn take_flag(&mut self) -> bool {
        self.take(1) != 0
    }

    fn rest(self) -> u32 {
        self.0
    }
}

/// The descriptors that were already there.
#[derive(Default)]
struct Seen {
    kinds: u32,
    call_masks: u32,
}

impl Seen {
    fn check_once(&mut self, kind: u32) -> Result {
        if self.kinds & 1 << kind != 0 {
            return Err(svc::INVALID_COMBINATION);
        }
        self.kinds |= 1 << kind;
        Ok(())
    }
}

fn user_permission(is_read_only: bool) -> Permission {
    if is_read_only {
        Permission::USER_READ
    } else {
        Permission::USER_READ_WRITE
    }
}

/// Returns the regions in a descriptor for them. Some have no mapping.
fn regions(word: u32) -> impl Iterator<Item = Result<(NamedRegion, Permission)>> {
    let mut fields = Fields::of(word);
    (0..3).filter_map(move |_| {
        let region = fields.take(6);
        let permission = user_permission(fields.take_flag());
        match region {
            // The second one is the buffer for traces, which this kernel does not
            // have. The homebrew loader has it in its descriptors.
            0 | 1 => None,
            2 => Some(Ok((NamedRegion::OnMemoryBootImage, permission))),
            3 => Some(Ok((NamedRegion::DeviceTree, permission))),
            _ => Some(Err(svc::NOT_FOUND)),
        }
    })
}

/// Checks that the regions in the descriptors of a new process exist, before
/// anything else of the process does.
#[doc(alias = "CheckCapabilities")]
pub fn check_regions(
    words: impl IntoIterator<Item = Result<u32>>,
    exists: impl Fn(NamedRegion) -> bool,
) -> Result {
    for word in words {
        let word = word?;
        if word.trailing_ones() != kind::MAP_REGION {
            continue;
        }
        for region in regions(word) {
            if !exists(region?.0) {
                return Err(svc::OUT_OF_RANGE);
            }
        }
    }
    Ok(())
}

impl Capabilities {
    /// The rights of no process.
    pub const EMPTY: Self = Self {
        calls: SvcSet::EMPTY,
        interrupts: [0; NUM_INTERRUPTS / 32],
        core_mask: 0,
        physical_core_mask: CoreMask::EMPTY,
        priority_mask: 0,
        debug: DebugPermission::None,
        handle_table_size: 0,
        kernel_version: KernelVersion::new(),
        program_type: 0,
    };

    /// Returns what a process has in a test, which can use the cores for processes
    /// and all calls in `calls`.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn simulated(kernel_version: KernelVersion, calls: &[SvcId]) -> Self {
        let mut capabilities = Self {
            core_mask: 0b1111,
            physical_core_mask: CoreMask::ALL,
            priority_mask: !0xF,
            handle_table_size: 64,
            kernel_version,
            ..Self::EMPTY
        };
        for &id in calls {
            capabilities.calls.set(id, true);
        }
        capabilities
    }

    /// Reads the descriptors of a process that starts with the kernel. Such a
    /// process can use every core.
    pub fn for_initial_process(words: &[u32], environment: &mut impl Environment) -> Result<Self> {
        let mut capabilities = Self {
            core_mask: u64::MAX,
            physical_core_mask: CoreMask::ALL,
            priority_mask: !0xF,
            kernel_version: KernelVersion::SUPPORTED,
            ..Self::EMPTY
        };
        capabilities.read(words.iter().copied().map(Ok), environment)?;
        Ok(capabilities)
    }

    /// Reads the descriptors of a process. They can come from another process, so
    /// reading each of them can fail.
    pub fn for_process(
        words: impl IntoIterator<Item = Result<u32>>,
        environment: &mut impl Environment,
    ) -> Result<Self> {
        let mut capabilities = Self::EMPTY;
        capabilities.read(words, environment)?;
        Ok(capabilities)
    }

    #[doc(alias = "SetCapabilities")]
    fn read(
        &mut self,
        words: impl IntoIterator<Item = Result<u32>>,
        environment: &mut impl Environment,
    ) -> Result {
        let mut words = words.into_iter();
        let mut seen = Seen::default();
        while let Some(word) = words.next() {
            let word = word?;
            if word.trailing_ones() == kind::MAP_RANGE {
                let size = words.next().ok_or(svc::INVALID_COMBINATION)??;
                if size.trailing_ones() != kind::MAP_RANGE {
                    return Err(svc::INVALID_COMBINATION);
                }
                map_range(word, size, environment)?;
            } else {
                self.apply(word, &mut seen, environment)?;
            }
        }
        Ok(())
    }

    #[doc(alias = "SetCapability")]
    fn apply(&mut self, word: u32, seen: &mut Seen, environment: &mut impl Environment) -> Result {
        let fields = Fields::of;
        match word.trailing_ones() {
            kind::PADDING => Ok(()),
            kind::SYSCALL_MASK => self.allow_calls(fields(word), seen),
            kind::MAP_IO_PAGE => {
                let address = u64::from(fields(word).take(24)) * PAGE_SIZE as u64;
                let address = check_range(address, PAGE_SIZE)?;
                environment.map_io(address, PAGE_SIZE, Permission::USER_READ_WRITE)
            }
            kind::MAP_REGION => regions(word).try_for_each(|region| {
                let (region, permission) = region?;
                environment.map_region(region, permission)
            }),
            kind::INTERRUPT_PAIR => self.allow_interrupts(fields(word), environment),
            kind::INVALID => Err(svc::INVALID_ARGUMENT),
            once => {
                seen.check_once(once)?;
                match once {
                    kind::CORE_PRIORITY => self.set_cores_and_priorities(fields(word)),
                    kind::PROGRAM_TYPE => self.set_program_type(fields(word)),
                    kind::KERNEL_VERSION => self.set_kernel_version(fields(word)),
                    kind::HANDLE_TABLE => self.set_handle_table_size(fields(word)),
                    kind::DEBUG_FLAGS => self.set_debug_permission(fields(word)),
                    _ => Err(svc::INVALID_ARGUMENT),
                }
            }
        }
    }

    fn set_cores_and_priorities(&mut self, mut fields: Fields) -> Result {
        if self.core_mask != 0 || self.priority_mask != 0 {
            return Err(svc::INVALID_ARGUMENT);
        }
        let lowest = fields.take(6);
        let highest = fields.take(6);
        let first_core = fields.take(8);
        let last_core = fields.take(8);
        if first_core > last_core || highest > lowest {
            return Err(svc::INVALID_COMBINATION);
        }
        if last_core as usize >= NUM_VIRTUAL_CORES {
            return Err(svc::INVALID_CORE_ID);
        }
        self.core_mask = bits(first_core, last_core);
        self.physical_core_mask = CoreMask::from_virtual(self.core_mask);
        self.priority_mask = bits(highest, lowest);
        // The first four priorities are for the kernel.
        if self.priority_mask & 0xF != 0 {
            return Err(svc::INVALID_ARGUMENT);
        }
        Ok(())
    }

    fn allow_calls(&mut self, mut fields: Fields, seen: &mut Seen) -> Result {
        const CALLS_PER_MASK: usize = 24;
        let mask = fields.take(CALLS_PER_MASK as u32);
        let index = fields.take(3);
        if seen.call_masks & 1 << index != 0 {
            return Err(svc::INVALID_COMBINATION);
        }
        seen.call_masks |= 1 << index;
        for bit in (0..CALLS_PER_MASK).filter(|bit| mask & 1 << bit != 0) {
            let id = CALLS_PER_MASK * index as usize + bit;
            if id >= SvcSet::CAPACITY {
                return Err(svc::OUT_OF_RANGE);
            }
            self.calls.set_raw(id, true);
        }
        Ok(())
    }

    fn allow_interrupts(&mut self, mut fields: Fields, environment: &impl Environment) -> Result {
        for id in [fields.take(10), fields.take(10)] {
            if id == NO_INTERRUPT {
                continue;
            }
            if !environment.is_interrupt_defined(id) {
                return Err(svc::OUT_OF_RANGE);
            }
            self.interrupts[id as usize / 32] |= 1 << (id % 32);
        }
        Ok(())
    }

    fn set_program_type(&mut self, mut fields: Fields) -> Result {
        let program_type = fields.take(3);
        if fields.rest() != 0 {
            return Err(svc::RESERVED_USED);
        }
        self.program_type = program_type;
        Ok(())
    }

    fn set_kernel_version(&mut self, fields: Fields) -> Result {
        if self.kernel_version.major() != 0 {
            return Err(svc::INVALID_ARGUMENT);
        }
        self.kernel_version = KernelVersion::from_bits(fields.rest());
        if self.kernel_version.major() == 0 {
            return Err(svc::INVALID_ARGUMENT);
        }
        Ok(())
    }

    fn set_handle_table_size(&mut self, mut fields: Fields) -> Result {
        let size = fields.take(10);
        if fields.rest() != 0 {
            return Err(svc::RESERVED_USED);
        }
        self.handle_table_size = size;
        Ok(())
    }

    fn set_debug_permission(&mut self, mut fields: Fields) -> Result {
        let flags = fields.take(3);
        if fields.rest() != 0 {
            return Err(svc::RESERVED_USED);
        }
        self.debug = match flags {
            0b000 => DebugPermission::None,
            0b001 => DebugPermission::Allow,
            0b010 => DebugPermission::ForceProduction,
            0b100 => DebugPermission::Force,
            _ => return Err(svc::INVALID_COMBINATION),
        };
        Ok(())
    }

    #[doc(alias = "GetSvcPermissions")]
    pub const fn calls(&self) -> &SvcSet {
        &self.calls
    }

    #[doc(alias = "IsPermittedInterrupt")]
    pub fn is_interrupt_allowed(&self, id: u32) -> bool {
        self.interrupts
            .get(id as usize / 32)
            .is_some_and(|word| word & 1 << (id % 32) != 0)
    }

    /// Returns the virtual cores that threads can use.
    #[doc(alias = "GetCoreMask")]
    pub const fn core_mask(&self) -> u64 {
        self.core_mask
    }

    pub const fn physical_core_mask(&self) -> CoreMask {
        self.physical_core_mask
    }

    pub const fn priority_mask(&self) -> u64 {
        self.priority_mask
    }

    /// Returns whether threads can have a priority.
    #[doc(alias = "CheckThreadPriority")]
    pub const fn is_priority_allowed(&self, priority: i32) -> bool {
        0 <= priority && priority < u64::BITS as i32 && self.priority_mask & 1 << priority != 0
    }

    pub const fn debug(&self) -> DebugPermission {
        self.debug
    }

    /// Returns the number of handles that the process can have, or zero for the
    /// default.
    pub const fn handle_table_size(&self) -> u32 {
        self.handle_table_size
    }

    #[doc(alias = "GetIntendedKernelVersion")]
    pub const fn kernel_version(&self) -> KernelVersion {
        self.kernel_version
    }

    pub const fn program_type(&self) -> u32 {
        self.program_type
    }
}

/// Returns a mask from the first to the last bit, which are below 64.
fn bits(first: u32, last: u32) -> u64 {
    (u64::MAX >> (63 - last)) & (u64::MAX << first)
}

fn check_range(address: u64, size: usize) -> Result<PhysicalAddress> {
    // Neither of them has enough bits for an overflow.
    if address + size as u64 > PHYSICAL_ADDRESS_END {
        return Err(svc::INVALID_ADDRESS);
    }
    Ok(PhysicalAddress::new(address))
}

fn map_range(address: u32, size: u32, environment: &mut impl Environment) -> Result {
    let mut address = Fields::of(address);
    let start = u64::from(address.take(24)) * PAGE_SIZE as u64;
    let permission = user_permission(address.take_flag());
    let mut size = Fields::of(size);
    let num_pages = size.take(20) as usize;
    if size.take(4) != 0 {
        return Err(svc::OUT_OF_RANGE);
    }
    if num_pages == 0 {
        return Err(svc::INVALID_SIZE);
    }
    let is_memory = size.take_flag();
    let size = num_pages * PAGE_SIZE;
    let start = check_range(start, size)?;
    if is_memory {
        environment.map_static(start, size, permission)
    } else {
        environment.map_io(start, size, permission)
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    #[derive(Debug, PartialEq, Eq)]
    enum Mapping {
        Io(u64, usize, Permission),
        Static(u64, usize, Permission),
        Region(NamedRegion, Permission),
    }

    #[derive(Default)]
    struct Fake(Vec<Mapping>);

    impl Environment for Fake {
        fn map_io(&mut self, address: PhysicalAddress, size: usize, p: Permission) -> Result {
            self.0.push(Mapping::Io(address.get(), size, p));
            Ok(())
        }

        fn map_static(&mut self, address: PhysicalAddress, size: usize, p: Permission) -> Result {
            self.0.push(Mapping::Static(address.get(), size, p));
            Ok(())
        }

        fn map_region(&mut self, region: NamedRegion, p: Permission) -> Result {
            self.0.push(Mapping::Region(region, p));
            Ok(())
        }

        fn is_interrupt_defined(&self, id: u32) -> bool {
            id < 224
        }
    }

    /// Builds a descriptor from its type and the values with their widths.
    fn word(kind: u32, values: &[(u32, u32)]) -> u32 {
        let mut shift = kind + 1;
        let mut word = (1 << kind) - 1;
        for &(value, bits) in values {
            word |= value << shift;
            shift += bits;
        }
        assert!(shift <= 32);
        word
    }

    fn read(words: &[u32]) -> Result<(Capabilities, Vec<Mapping>)> {
        let mut environment = Fake::default();
        let words = words.iter().copied().map(Ok);
        let capabilities = Capabilities::for_process(words, &mut environment)?;
        Ok((capabilities, environment.0))
    }

    fn error(words: &[u32]) -> ams_results::Error {
        read(words).expect_err("the descriptors are wrong")
    }

    fn cores(lowest: u32, highest: u32, first: u32, last: u32) -> u32 {
        word(3, &[(lowest, 6), (highest, 6), (first, 8), (last, 8)])
    }

    #[test]
    fn descriptors_set_rights() {
        let (capabilities, mappings) = read(&[
            cores(59, 28, 0, 2),
            word(4, &[(1 << 1 | 1 << 23, 24), (0, 3)]),
            word(4, &[(1 << 23, 24), (7, 3)]),
            word(11, &[(35, 10), (0x3FF, 10)]),
            word(13, &[(1, 3)]),
            word(14, &[(2, 4), (10, 13)]),
            word(15, &[(512, 10)]),
            word(16, &[(0b010, 3)]),
            u32::MAX,
            u32::MAX,
        ])
        .unwrap();
        assert!(mappings.is_empty());
        assert_eq!(capabilities.core_mask(), 0b111);
        assert_eq!(capabilities.physical_core_mask().bits(), 0b111);
        let allowed: Vec<_> = (-1..70)
            .filter(|&priority| capabilities.is_priority_allowed(priority))
            .collect();
        assert_eq!(allowed, (28..=59).collect::<Vec<_>>());
        let calls: Vec<_> = (0..300)
            .filter(|&id| capabilities.calls().contains(id))
            .collect();
        assert_eq!(calls, [1, 23, 0xBF]);
        assert!(capabilities.is_interrupt_allowed(35));
        assert!(!capabilities.is_interrupt_allowed(0x3FF));
        assert!(!capabilities.is_interrupt_allowed(u32::MAX));
        assert_eq!(capabilities.program_type(), 1);
        assert_eq!(capabilities.kernel_version(), KernelVersion::encode(10, 2));
        assert_eq!(capabilities.handle_table_size(), 512);
        assert_eq!(capabilities.debug(), DebugPermission::ForceProduction);
    }

    #[test]
    fn descriptors_map_memory() {
        let range = |address, is_read_only| word(6, &[(address, 24), (is_read_only, 1)]);
        let size = |pages, reserved, normal| word(6, &[(pages, 20), (reserved, 4), (normal, 1)]);
        let (_, mappings) = read(&[
            range(0x50000, 0),
            size(4, 0, 0),
            range(0x80000, 1),
            size(1, 0, 1),
            word(7, &[(0x70006, 24)]),
            word(10, &[(0, 6), (0, 1), (1, 6), (0, 1), (3, 6), (1, 1)]),
        ])
        .unwrap();
        assert_eq!(
            mappings,
            [
                Mapping::Io(0x5000_0000, 0x4000, Permission::USER_READ_WRITE),
                Mapping::Static(0x8000_0000, 0x1000, Permission::USER_READ),
                Mapping::Io(0x7000_6000, 0x1000, Permission::USER_READ_WRITE),
                Mapping::Region(NamedRegion::DeviceTree, Permission::USER_READ),
            ]
        );

        assert_eq!(error(&[range(1, 0)]), svc::INVALID_COMBINATION);
        assert_eq!(error(&[range(1, 0), u32::MAX]), svc::INVALID_COMBINATION);
        assert_eq!(error(&[range(1, 0), size(0, 0, 0)]), svc::INVALID_SIZE);
        assert_eq!(error(&[range(1, 0), size(1, 1, 0)]), svc::OUT_OF_RANGE);
        // The last page is the end of what can be named.
        assert!(read(&[range(0xFF_FFFF, 0), size(1, 0, 0)]).is_ok());
        let too_far = [range(0xFF_FFFF, 0), size(2, 0, 0)];
        assert_eq!(error(&too_far), svc::INVALID_ADDRESS);
        let unknown = word(10, &[(4, 6)]);
        assert_eq!(error(&[unknown]), svc::NOT_FOUND);
    }

    #[test]
    fn malformed_descriptors_are_errors() {
        for (words, expected) in [
            (&[0][..], svc::INVALID_ARGUMENT),
            (&[word(5, &[])], svc::INVALID_ARGUMENT),
            (&[word(31, &[])], svc::INVALID_ARGUMENT),
            (&[cores(10, 20, 0, 0)], svc::INVALID_COMBINATION),
            (&[cores(20, 20, 1, 0)], svc::INVALID_COMBINATION),
            (&[cores(20, 20, 0, 64)], svc::INVALID_CORE_ID),
            (&[cores(20, 3, 0, 0)], svc::INVALID_ARGUMENT),
            (
                &[cores(20, 20, 0, 0), cores(20, 20, 0, 0)],
                svc::INVALID_COMBINATION,
            ),
            (
                &[word(4, &[(1, 24)]), word(4, &[(2, 24)])],
                svc::INVALID_COMBINATION,
            ),
            (&[word(11, &[(35, 10), (300, 10)])], svc::OUT_OF_RANGE),
            (&[word(13, &[(1, 3), (1, 1)])], svc::RESERVED_USED),
            (&[word(14, &[(1, 4), (0, 13)])], svc::INVALID_ARGUMENT),
            (&[word(15, &[(1, 10), (1, 1)])], svc::RESERVED_USED),
            (&[word(16, &[(0b1000, 4)])], svc::RESERVED_USED),
            (&[word(16, &[(0b101, 3)])], svc::INVALID_COMBINATION),
        ] {
            assert_eq!(error(words), expected, "{words:x?}");
        }

        let unreadable = [Ok(u32::MAX), Err(svc::INVALID_POINTER)];
        let result = Capabilities::for_process(unreadable, &mut Fake::default());
        assert_eq!(result.unwrap_err(), svc::INVALID_POINTER);
    }

    #[test]
    fn initial_processes_have_every_core() {
        let mut environment = Fake::default();
        let calls = word(4, &[(0xFF, 24), (0, 3)]);
        let capabilities = Capabilities::for_initial_process(&[calls], &mut environment).unwrap();
        assert_eq!(capabilities.physical_core_mask(), CoreMask::ALL);
        assert_eq!(capabilities.core_mask(), u64::MAX);
        assert!(capabilities.is_priority_allowed(4));
        assert!(!capabilities.is_priority_allowed(3));
        assert_eq!(capabilities.kernel_version(), KernelVersion::SUPPORTED);
        let again = Capabilities::for_initial_process(&[cores(20, 20, 0, 0)], &mut environment);
        assert_eq!(again.unwrap_err(), svc::INVALID_ARGUMENT);
    }

    #[test]
    fn regions_are_checked_early() {
        let words = [cores(20, 20, 0, 0), word(10, &[(2, 6), (0, 1), (3, 6)])];
        let words = || words.iter().copied().map(Ok);
        assert_eq!(check_regions(words(), |_| true), Ok(()));
        let result = check_regions(words(), |region| region != NamedRegion::DeviceTree);
        assert_eq!(result, Err(svc::OUT_OF_RANGE));
    }

    #[test]
    fn call_sets_change() {
        let mut calls = SvcSet::EMPTY;
        calls.set(SvcId::ReturnFromException, true);
        assert!(calls.contains(SvcId::ReturnFromException as u32));
        assert_eq!(SvcSet::from_words(calls.to_words()), calls);
        calls.set(SvcId::ReturnFromException, false);
        assert_eq!(calls, SvcSet::EMPTY);
    }
}
