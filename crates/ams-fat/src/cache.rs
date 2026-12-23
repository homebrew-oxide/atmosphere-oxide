// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use crate::directory::Search;
use crate::{BlockDevice, SECTOR_SIZE};

pub(crate) type Sector = [u8; SECTOR_SIZE];

#[repr(C, align(64))]
pub(crate) struct AlignedSector(Sector);

/// The memory that a [`Volume`](crate::Volume) needs for sectors and searches. It
/// has almost 3 KiB, so put it into a `static` if the stack is small.
pub struct Buffers {
    pub(crate) sectors: [AlignedSector; 2],
    pub(crate) search: Search,
}

impl Buffers {
    pub const fn new() -> Self {
        Self {
            sectors: [const { AlignedSector([0; SECTOR_SIZE]) }; 2],
            search: Search::EMPTY,
        }
    }

    /// Returns memory for one sector, for other uses while there is no volume.
    pub const fn sector(&mut self) -> &mut [u8; SECTOR_SIZE] {
        &mut self.sectors[0].0
    }
}

impl Default for Buffers {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Buffers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Buffers")
    }
}

/// What a buffer is for. The two are separate, so that small writes to the end
/// of a file do not compete with the allocation table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Metadata = 0,
    Data = 1,
}

impl Slot {
    const fn other(self) -> Self {
        match self {
            Self::Metadata => Self::Data,
            Self::Data => Self::Metadata,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct State {
    sector: Option<u32>,
    is_dirty: bool,
}

/// The copies of an allocation table.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mirror {
    pub start: u32,
    pub sectors: u32,
    /// Without the first one.
    pub copies: u32,
}

/// Holds the last used sectors. A sector is never in both slots.
pub(crate) struct Cache<'a, D> {
    device: D,
    buffers: &'a mut [AlignedSector; 2],
    states: [State; 2],
    mirror: Option<Mirror>,
}

impl<'a, D: BlockDevice> Cache<'a, D> {
    pub fn new(device: D, buffers: &'a mut [AlignedSector; 2]) -> Self {
        Self {
            device,
            buffers,
            states: [State::default(); 2],
            mirror: None,
        }
    }

    pub fn set_mirror(&mut self, mirror: Option<Mirror>) {
        self.mirror = mirror;
    }

    pub fn into_device(self) -> D {
        self.device
    }

    pub fn get(&mut self, slot: Slot, sector: u32) -> Result<&Sector, D::Error> {
        self.load(slot, sector)?;
        Ok(&self.buffers[slot as usize].0)
    }

    pub fn modify(&mut self, slot: Slot, sector: u32) -> Result<&mut Sector, D::Error> {
        self.load(slot, sector)?;
        self.states[slot as usize].is_dirty = true;
        Ok(&mut self.buffers[slot as usize].0)
    }

    /// Like [`Self::modify`], but the sector starts with zeros instead of its
    /// old content.
    pub fn replace(&mut self, slot: Slot, sector: u32) -> Result<&mut Sector, D::Error> {
        self.write_back(slot)?;
        self.forget(sector, 1);
        self.states[slot as usize] = State {
            sector: Some(sector),
            is_dirty: true,
        };
        let buffer = &mut self.buffers[slot as usize].0;
        buffer.fill(0);
        Ok(buffer)
    }

    fn load(&mut self, slot: Slot, sector: u32) -> Result<(), D::Error> {
        if self.states[slot as usize].sector == Some(sector) {
            return Ok(());
        }
        self.write_back(slot)?;
        if self.states[slot.other() as usize].sector == Some(sector) {
            self.write_back(slot.other())?;
            self.states[slot.other() as usize] = State::default();
        }

        self.states[slot as usize] = State::default();
        self.device
            .read(sector, &mut self.buffers[slot as usize].0)?;
        self.states[slot as usize].sector = Some(sector);
        Ok(())
    }

    fn write_back(&mut self, slot: Slot) -> Result<(), D::Error> {
        let state = &mut self.states[slot as usize];
        let (Some(sector), true) = (state.sector, state.is_dirty) else {
            return Ok(());
        };
        let buffer = &self.buffers[slot as usize].0;
        self.device.write(sector, buffer)?;
        if let Some(mirror) = self.mirror
            && sector
                .checked_sub(mirror.start)
                .is_some_and(|offset| offset < mirror.sectors)
        {
            for copy in 1..=mirror.copies {
                self.device.write(sector + copy * mirror.sectors, buffer)?;
            }
        }
        state.is_dirty = false;
        Ok(())
    }

    /// Drops the sectors without writing them.
    fn forget(&mut self, sector: u32, count: u32) {
        for state in &mut self.states {
            if state
                .sector
                .is_some_and(|cached| cached.wrapping_sub(sector) < count)
            {
                *state = State::default();
            }
        }
    }

    /// Reads whole sectors past the buffers.
    pub fn read_direct(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), D::Error> {
        self.write_back(Slot::Data)?;
        self.write_back(Slot::Metadata)?;
        self.device.read(sector, buffer)
    }

    /// Writes whole sectors past the buffers.
    pub fn write_direct(&mut self, sector: u32, buffer: &[u8]) -> Result<(), D::Error> {
        self.forget(sector, (buffer.len() / SECTOR_SIZE) as u32);
        self.device.write(sector, buffer)
    }

    pub fn flush(&mut self) -> Result<(), D::Error> {
        self.write_back(Slot::Data)?;
        self.write_back(Slot::Metadata)?;
        self.device.flush()
    }
}
