// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Which games need more memory for their images, and where it comes from.

use alloc::sync::{Arc, Weak};

use ams_diag::log;
use ams_memlet::Memlet;
use ams_ncm_types::ProgramId;
use ams_os::expect_success;
use ams_os::memory::MemoryBlock;
use ams_results::Result;
use ams_sm::ServiceManager;

use crate::heap::{BuildHeap, Region};

const MIB: usize = 1 << 20;

#[doc(alias = "MaximumRomfsBuildAppletMemorySize")]
const APPLET_MEMORY_SIZE_MAX: usize = 32 * MIB;

/// A game with the sizes of the memory that it can miss, and of the memory that the system can.
#[doc(alias = "ApplicationWithDynamicHeapInfo")]
struct Game {
    program_id: u64,
    application_size: usize,
    system_size: usize,
}

const fn game(program_id: u64, application_size: usize, system_size: usize) -> Game {
    Game {
        program_id,
        application_size,
        system_size,
    }
}

#[doc(alias = "ApplicationsWithDynamicHeap")]
const GAMES: [Game; 10] = [
    // Danganronpa V3: Killing Harmony Anniversary Edition. It crashes with less.
    game(0x0100_63F0_1417_6000, 16 * MIB, 0),
    // Until Then. Needs about 34 MiB.
    game(0x0100_19C0_2300_4000, 16 * MIB, 0),
    // Trails in the Sky 1st Chapter. It crashes with less.
    game(0x0100_2C90_2277_0000, 16 * MIB, 0),
    // Trails in the Sky 2nd Chapter for the world, Asia and Japan. Needs about 16 MiB.
    game(0x0100_7A20_2754_8000, 8 * MIB, 0),
    game(0x0100_E8B0_28B5_4000, 8 * MIB, 0),
    game(0x0100_2270_268E_0000, 8 * MIB, 0),
    // STAR WARS: Knights of the Old Republic II: The Sith Lords. It crashes with less.
    game(0x0100_B2C0_1625_2000, 16 * MIB, 0),
    // Animal Crossing: New Horizons. Needs about 24 MiB.
    game(0x0100_6F80_0232_6000, 16 * MIB, 0),
    // Fire Emblem: Engage. Needs more than 32 MiB.
    game(0x0100_A630_1214_E000, 20 * MIB, 0),
    // The Legend of Zelda: Tears of the Kingdom. Needs about 48 MiB. Version 1.0.0 can miss at most
    // 16 MiB, and 1.1.0 at most 12 MiB.
    game(0x0100_F2C0_115B_6000, 10 * MIB, 8 * MIB),
];

/// The memory for the game that starts next or runs.
#[derive(Debug)]
pub(crate) struct DynamicHeap {
    program_id: ProgramId,
    application_size: usize,
    system_size: usize,
    /// Is zero after the first build, because the applets need their memory when the game runs.
    applet_size: usize,
    application: Weak<Region>,
    system: Weak<Region>,
}

impl DynamicHeap {
    pub const fn new() -> Self {
        Self {
            program_id: ProgramId::INVALID,
            application_size: 0,
            system_size: 0,
            applet_size: 0,
            application: Weak::new(),
            system: Weak::new(),
        }
    }

    /// Returns the game that has memory of its own.
    pub fn program_id(&self) -> Option<ProgramId> {
        (self.application_size > 0).then_some(self.program_id)
    }

    /// Forgets the last game.
    ///
    /// # Panics
    ///
    /// Panics if its image still exists. The next program gets the memory, so it has to be free.
    pub fn reset(&mut self) {
        let regions = [&self.application, &self.system];
        assert!(
            regions.iter().all(|region| region.strong_count() == 0),
            "the last game still uses its image"
        );
        *self = Self::new();
    }

    /// Sets the game that starts next, and returns how much memory of applications it needs.
    pub fn configure(&mut self, program_id: ProgramId) -> usize {
        let game = GAMES.iter().find(|game| game.program_id == program_id.0);
        let (application_size, system_size) =
            game.map_or((0, 0), |game| (game.application_size, game.system_size));
        *self = Self {
            program_id,
            application_size,
            system_size,
            applet_size: APPLET_MEMORY_SIZE_MAX,
            ..Self::new()
        };
        application_size
    }

    /// Returns the memory for the build of an image.
    #[doc(alias = "InitializeDynamicHeapForBuildRomfs")]
    pub fn for_build(&mut self, program_id: ProgramId) -> BuildHeap {
        if self.program_id() != Some(program_id) {
            return BuildHeap::default();
        }
        BuildHeap {
            application: map(&mut self.application, self.application_size, |size| {
                MemoryBlock::from_unsafe_pool(size).map(Region::from_block)
            }),
            system: map(
                &mut self.system,
                self.system_size,
                Region::from_process_heap,
            ),
            applet: map_applet_memory(core::mem::take(&mut self.applet_size)),
        }
    }
}

/// Returns the region if it still exists, and else makes a new one unless the size is zero.
fn map(
    region: &mut Weak<Region>,
    size: usize,
    create: impl FnOnce(usize) -> Result<Region>,
) -> Option<Arc<Region>> {
    if size == 0 {
        return None;
    }
    Some(region.upgrade().unwrap_or_else(|| {
        let new = Arc::new(expect_success(create(size)));
        *region = Arc::downgrade(&new);
        new
    }))
}

#[doc(alias = "MapAppletMemory")]
fn map_applet_memory(size: usize) -> Option<Arc<Region>> {
    if size == 0 {
        return None;
    }
    let memlet = ServiceManager::open().and_then(|services| Memlet::open(&services));
    match memlet.and_then(|memlet| memlet.create_applet_shared_memory(size)) {
        Ok(memory) => {
            // SAFETY: `memlet` made the memory for this program and does not map it.
            #[allow(unsafe_code)]
            let region = unsafe { Region::from_shared(memory) };
            Some(Arc::new(expect_success(region)))
        }
        // The build can still succeed with the other memory.
        Err(error) => {
            log!("the applets have no memory for a RomFS image: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use ams_memlet::{IMemletService, SERVICE_NAME};
    use ams_results::os;
    use ams_sf::{Object, OutMoveHandle, ServerManager};
    use ams_sm_mock::MockServices;
    use ams_svc_user::simulation;

    use super::*;

    const GAME: ProgramId = ProgramId(0x0100_F2C0_115B_6000);

    fn sizes(heap: &BuildHeap) -> [Option<usize>; 2] {
        [&heap.application, &heap.system].map(|region| region.as_ref().map(|region| region.size()))
    }

    /// Has no memory to lend.
    struct Empty;

    impl IMemletService for Empty {
        fn create_applet_shared_memory(&self, _: u64) -> Result<(u64, OutMoveHandle)> {
            Err(os::OUT_OF_MEMORY)
        }
    }

    #[test]
    fn only_the_configured_game_gets_memory() {
        static MANAGER: MockServices = MockServices::new();
        static SERVER: ServerManager<1, 4> = ServerManager::new();

        simulation::run(|| {
            MANAGER.start();
            let memlet = Object::<dyn IMemletService>::from_static(&Empty);
            MANAGER.serve(SERVICE_NAME, &SERVER, memlet);

            let mut heap = DynamicHeap::new();
            assert_eq!(sizes(&heap.for_build(GAME)), [None, None]);
            assert_eq!(heap.configure(ProgramId(GAME.0 + 1)), 0);
            assert_eq!(heap.program_id(), None);
            assert_eq!(heap.configure(GAME), 10 * MIB);
            assert_eq!(heap.program_id(), Some(GAME));

            assert_eq!(sizes(&heap.for_build(ProgramId(1))), [None, None]);
            // The image of another program did not use up the memory of the applets.
            assert_eq!(heap.applet_size, APPLET_MEMORY_SIZE_MAX);
            // The build goes on without memory of the applets.
            let build = heap.for_build(GAME);
            assert_eq!(sizes(&build), [Some(10 * MIB), Some(8 * MIB)]);
            assert!(build.applet.is_none());
            assert_eq!(heap.applet_size, 0);

            // Another build shares the memory as long as an image has it.
            let second = heap.for_build(GAME);
            for (first, second) in [
                (&build.application, &second.application),
                (&build.system, &second.system),
            ] {
                assert!(Arc::ptr_eq(
                    first.as_ref().unwrap(),
                    second.as_ref().unwrap()
                ));
            }
            drop((build, second));
            heap.reset();
            assert_eq!(heap.program_id(), None);
        });
    }

    #[test]
    #[should_panic = "the last game still uses its image"]
    fn a_new_game_needs_the_memory_of_the_last_one() {
        simulation::run(|| {
            let mut heap = DynamicHeap::new();
            heap.configure(GAME);
            heap.applet_size = 0;
            let _build = heap.for_build(GAME);
            heap.reset();
        });
    }
}
