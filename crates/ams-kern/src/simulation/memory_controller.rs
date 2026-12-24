// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A memory controller that translates addresses for devices.
//!
//! It keeps old entries and translations until the kernel tells it to forget them,
//! so a test finds out if the kernel does not.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};
use ams_reg::{Block, Register};
use ams_tegra::mc::{self, Mc};

use crate::memory;

pub(super) const ADDRESSES: Range<u64> = 0x7001_9000..0x7001_A000;
const NUM_REGISTERS: usize = Mc::SIZE / size_of::<u32>();
const NUM_DIRECTORIES: usize = 0x80;

const HAS_TABLE: u32 = 1 << 28;
const IS_WRITABLE: u32 = 1 << 30;
const IS_READABLE: u32 = 1 << 31;
/// The bits of a page number that are the same in a whole section.
const SECTION: u32 = 0xF_FC00;

struct State {
    registers: [u32; NUM_REGISTERS],
    directories: [u32; NUM_DIRECTORIES],
    lines: BTreeMap<PhysicalAddress, [u32; 4]>,
    /// The entry for each page of a directory.
    translations: BTreeMap<(u32, u32), u32>,
}

static STATE: Mutex<State> = Mutex::new(State::NEW);

/// How often the controller has lost its power.
static LOSSES: AtomicUsize = AtomicUsize::new(0);

/// Forgets everything.
pub(super) fn lose_power() {
    *STATE.lock().unwrap() = State::NEW;
    LOSSES.fetch_add(1, Relaxed);
}

pub fn losses() -> usize {
    LOSSES.load(Relaxed)
}

/// Changes the bits in `mask` of a register, and returns the new value.
pub(super) fn access(address: u64, mask: u32, value: u32) -> u32 {
    let offset = (address - ADDRESSES.start) as usize;
    let mut state = STATE.lock().unwrap();
    let is = |register: Register<Mc>| register.offset() == offset;
    let slot = if is(mc::SMMU_PTB_DATA) {
        let number = state.read(mc::SMMU_PTB_ASID);
        &mut state.directories[number as usize]
    } else {
        &mut state.registers[offset / size_of::<u32>()]
    };
    *slot = *slot & !mask | value & mask;
    let new = *slot;
    if mask != 0 && is(mc::SMMU_TLB_FLUSH) {
        state.forget_translations(new);
    } else if mask != 0 && is(mc::SMMU_PTC_FLUSH_0) {
        state.forget_lines(new);
    }
    new
}

impl State {
    const NEW: Self = Self {
        registers: [0; NUM_REGISTERS],
        directories: [0; NUM_DIRECTORIES],
        lines: BTreeMap::new(),
        translations: BTreeMap::new(),
    };

    fn read(&self, register: Register<Mc>) -> u32 {
        self.registers[register.offset() / size_of::<u32>()]
    }

    fn forget_translations(&mut self, which: u32) {
        let is_section = which & 3 == 2;
        self.translations.retain(|&(number, page), _| {
            let is_other = which >> 31 != 0 && which >> 24 & 0x7F != number;
            let is_outside = is_section && which & SECTION != page & SECTION;
            is_other || is_outside
        });
    }

    fn forget_lines(&mut self, which: u32) {
        if which & 1 == 0 {
            self.lines.clear();
        } else {
            let high = u64::from(self.read(mc::SMMU_PTC_FLUSH_1)) << 32;
            let line = PhysicalAddress::new(high | u64::from(which & !0xF));
            self.lines.remove(&line);
        }
    }

    /// Returns an entry of a directory or a table, if it allows anything.
    fn entry(&mut self, table: u32, index: u32) -> Option<u32> {
        let line = page_address(table) + (index / 4 * 16) as usize;
        let line = self.lines.entry(line).or_insert_with(|| {
            let words = memory::get().linear().words(line, 4);
            std::array::from_fn(|index| words[index].load(Relaxed))
        });
        let entry = line[(index % 4) as usize];
        (entry & (IS_READABLE | IS_WRITABLE) != 0).then_some(entry)
    }

    fn find_entry(&mut self, number: u32, page: u32) -> Option<u32> {
        if let Some(&entry) = self.translations.get(&(number, page)) {
            return Some(entry);
        }
        let section = self.entry(self.directories[number as usize], page / 1024)?;
        let index = page % 1024;
        let entry = if section & HAS_TABLE != 0 {
            self.entry(section, index)?
        } else {
            section + index
        };
        self.translations.insert((number, page), entry);
        Some(entry)
    }
}

fn page_address(entry: u32) -> PhysicalAddress {
    PhysicalAddress::new(u64::from(entry & 0x3F_FFFF) * PAGE_SIZE as u64)
}

/// Returns what a device finds at an address, and whether it can change that. The
/// device is given by the register for its directories.
///
/// # Panics
///
/// Panics if the kernel has not turned the translation on.
pub fn translate(device: Register<Mc>, address: u64) -> Option<(PhysicalAddress, bool)> {
    let mut state = STATE.lock().unwrap();
    let numbers = state.read(device);
    assert!(numbers >> 31 != 0 && state.read(mc::SMMU_CONFIG) == 1);
    let number = numbers >> (8 * (address >> 32)) & 0x7F;
    let entry = state.find_entry(number, address as u32 / PAGE_SIZE as u32)?;
    let offset = address as usize % PAGE_SIZE;
    Some((page_address(entry) + offset, entry & IS_WRITABLE != 0))
}
