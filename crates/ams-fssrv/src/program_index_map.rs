// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;

use ams_fs::ProgramIndexMapInfo;
use ams_ncm_types::ProgramId;
use ams_os::Mutex;
use ams_results::{Result, fs};

/// The programs of applications that have several of them.
#[doc(alias = "ProgramIndexMapInfoManager")]
#[derive(Debug, Default)]
pub struct ProgramIndexMap(Mutex<Vec<ProgramIndexMapInfo>>);

impl ProgramIndexMap {
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    pub fn clear(&self) {
        *self.0.lock() = Vec::new();
    }

    /// Replaces all programs. After an error there are none.
    pub fn reset(&self, infos: impl ExactSizeIterator<Item = ProgramIndexMapInfo>) -> Result {
        let mut programs = self.0.lock();
        *programs = Vec::new();
        programs
            .try_reserve_exact(infos.len())
            .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_NEW)?;
        programs.extend(infos);
        Ok(())
    }

    #[doc(alias = "GetProgramCount")]
    pub fn len(&self) -> usize {
        self.0.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, program_id: ProgramId) -> Option<ProgramIndexMapInfo> {
        find(&self.0.lock(), program_id)
    }

    /// Returns the program with this index in the application that has `program_id`.
    ///
    /// The result is [`ProgramId::INVALID`] if there is none.
    #[doc(alias = "GetProgramId")]
    pub fn program_id(&self, program_id: ProgramId, program_index: u8) -> ProgramId {
        let programs = self.0.lock();
        find(&programs, program_id)
            .and_then(|info| {
                programs.iter().find(|other| {
                    other.base_program_id == info.base_program_id
                        && other.program_index == program_index
                })
            })
            .map_or(ProgramId::INVALID, |info| info.program_id)
    }
}

fn find(programs: &[ProgramIndexMapInfo], program_id: ProgramId) -> Option<ProgramIndexMapInfo> {
    programs
        .iter()
        .find(|info| info.program_id == program_id)
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_find_each_other() {
        let info =
            |id, base, index| ProgramIndexMapInfo::new(ProgramId(id), ProgramId(base), index);
        let infos = [info(10, 10, 0), info(11, 10, 1), info(20, 20, 0)];
        let map = ProgramIndexMap::new();
        map.reset(infos.into_iter()).unwrap();

        assert_eq!(map.len(), 3);
        assert_eq!(map.get(ProgramId(11)), Some(infos[1]));
        assert_eq!(map.get(ProgramId(12)), None);
        assert_eq!(map.program_id(ProgramId(10), 1), ProgramId(11));
        assert_eq!(map.program_id(ProgramId(11), 0), ProgramId(10));
        assert_eq!(map.program_id(ProgramId(20), 1), ProgramId::INVALID);
        assert_eq!(map.program_id(ProgramId(12), 0), ProgramId::INVALID);

        map.reset([info(30, 30, 0)].into_iter()).unwrap();
        assert_eq!(map.get(ProgramId(10)), None);
        map.clear();
        assert!(map.is_empty());
    }
}
