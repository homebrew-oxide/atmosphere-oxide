// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs cheats on made-up applications, and talks to the service like other programs do.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use ams_cheat::{CheatManager, CheatMemory, Options};
use ams_dmnt::{CheatDefinition, CheatEntry, CheatService, FrozenAddressEntry, ICheatInterface};
use ams_fs_mock::MockFileSystem;
use ams_ldr::ModuleInfo;
use ams_ncm_types::{ProgramId, ProgramLocation, StorageId};
use ams_os::thread::{ThreadOptions, ThreadStorage, sleep};
use ams_os::{ClearMode, KernelEvent, set_target_firmware};
use ams_pm::ResourceLimitGroup;
use ams_results::dmnt::cheat::*;
use ams_results::{pm, svc};
use ams_sf::*;
use ams_sm::{OverrideFlags, OverrideStatus};
use ams_svc_user::aarch64::ThreadContext;
use ams_svc_user::simulation::{
    self, DebugRegisters, OtherMemory, OtherProcess, OtherThread, Program,
};
use ams_svc_user::{
    ContinueFlag, InfoType, MemoryInfo, MemoryPermission, MemoryState, ProcessExitReason,
};
use ams_util::TimeSpan;

const PROCESS: u64 = 0x86;
const PROGRAM: u64 = 0x0100_0000_0001_2340;
const RTLD: u64 = 0x800_0000;
const MAIN: u64 = 0x810_0000;
const DATA: u64 = MAIN + 0x1000;
const HEAP: u64 = 0x20_0000_0000;

const CHEATS: &str = "/atmosphere/contents/0100000000012340/cheats/a0a1a2a3a4a5a6a7.txt";
const TOGGLES: &str = "/atmosphere/contents/0100000000012340/cheats/toggles.txt";

/// Longer than the time between two runs of the cheats.
const TICK: TimeSpan = TimeSpan::from_millis(100);

/// The process manager and the loader.
struct System {
    game: Mutex<Game>,
    created: KernelEvent,
}

#[derive(Default)]
struct Game {
    process_id: Option<u64>,
    is_cheat_enabled: bool,
    module_count: usize,
    starts: Vec<u64>,
}

impl System {
    fn game(&self) -> std::sync::MutexGuard<'_, Game> {
        self.game.lock().unwrap()
    }
}

impl ams_pm::IDebugMonitorInterface for System {
    fn get_exception_process_id_list(&self, _process_ids: OutArray<'_, u64>) -> Result<u32> {
        unimplemented!()
    }

    fn start_process(&self, process_id: u64) -> Result {
        self.game().starts.push(process_id);
        simulation::with_process(process_id, |process| process.start_thread(thread(1, 0)));
        Ok(())
    }

    fn get_process_id(&self, _program_id: ProgramId) -> Result<u64> {
        unimplemented!()
    }

    fn hook_to_create_process(&self, _program_id: ProgramId) -> Result<OutCopyHandle> {
        unimplemented!()
    }

    fn get_application_process_id(&self) -> Result<u64> {
        self.game().process_id.ok_or(pm::PROCESS_NOT_FOUND)
    }

    fn hook_to_create_application_process(&self) -> Result<OutCopyHandle> {
        Ok(OutCopyHandle::Kept(self.created.readable().unwrap()))
    }

    fn clear_hook(&self, _which: u32) -> Result {
        unimplemented!()
    }

    fn get_program_id(&self, _process_id: u64) -> Result<ProgramId> {
        unimplemented!()
    }

    fn get_process_info(
        &self,
        process_id: u64,
    ) -> Result<(OutCopyHandle, ProgramLocation, OverrideStatus)> {
        let mut flags = OverrideFlags::empty();
        flags.set(OverrideFlags::CHEAT_ENABLED, self.game().is_cheat_enabled);
        Ok((
            simulation::process_handle(process_id).into(),
            ProgramLocation::new(ProgramId(PROGRAM), StorageId::SD_CARD),
            OverrideStatus {
                keys_held: 0,
                flags,
            },
        ))
    }

    fn get_current_limit_info(
        &self,
        _group: ResourceLimitGroup,
        _resource: u32,
    ) -> Result<(i64, i64)> {
        unimplemented!()
    }
}

impl ams_ldr::IDebugMonitorInterface for System {
    fn set_program_argument_deprecated(
        &self,
        _program_id: ProgramId,
        _arguments: InPointerBuffer<'_>,
        _size: u32,
    ) -> Result {
        unimplemented!()
    }

    fn set_program_argument(
        &self,
        _program_id: ProgramId,
        _arguments: InPointerBuffer<'_>,
    ) -> Result {
        unimplemented!()
    }

    fn flush_arguments(&self) -> Result {
        unimplemented!()
    }

    fn get_process_module_info(
        &self,
        mut modules: OutPointerArray<'_, ModuleInfo>,
        process_id: u64,
    ) -> Result<u32> {
        assert_eq!(Some(process_id), self.game().process_id);
        let module = |address, first: u8| ModuleInfo {
            module_id: core::array::from_fn(|index| first + index as u8),
            address,
            size: 0x2000,
        };
        let all = [module(RTLD, 0), module(MAIN, 0xA0)];
        let count = self.game().module_count;
        Ok(modules.copy_from(&all[2 - count..]) as u32)
    }

    fn has_launched_boot_program(&self, _program_id: ProgramId) -> Result<bool> {
        unimplemented!()
    }
}

fn thread(id: u64, core: u32) -> OtherThread {
    let mut thread = OtherThread::new(id, DATA + 0xE00, ThreadContext::default());
    thread.core = core;
    thread
}

/// Counts how often it continues.
struct Counter;

const COUNTER: u64 = DATA + 0x800;

impl Program for Counter {
    fn run(&mut self, process: &mut OtherProcess, _registers: &DebugRegisters) {
        process.bytes(COUNTER).unwrap()[0] += 1;
    }
}

fn application() -> OtherProcess {
    let mut process = OtherProcess::new(PROCESS, PROGRAM, "game").with_program(Counter);
    let memory = |address, state, permission, size: usize| {
        OtherMemory::new(address, state, permission, vec![0; size])
    };
    process.memory = vec![
        memory(
            MAIN,
            MemoryState::CODE,
            MemoryPermission::READ_EXECUTE,
            0x1000,
        ),
        memory(
            DATA,
            MemoryState::CODE_DATA,
            MemoryPermission::READ_WRITE,
            0x1000,
        ),
        memory(
            HEAP,
            MemoryState::NORMAL,
            MemoryPermission::READ_WRITE,
            0x3_0000,
        ),
    ];
    process.info.extend([
        (InfoType::ALIAS_REGION_ADDRESS, 0x10_0000_0000),
        (InfoType::ALIAS_REGION_SIZE, 0x1000_0000),
        (InfoType::HEAP_REGION_ADDRESS, HEAP),
        (InfoType::HEAP_REGION_SIZE, 0x2000_0000),
        (InfoType::ASLR_REGION_ADDRESS, RTLD),
        (InfoType::ASLR_REGION_SIZE, 0x7F_F800_0000),
    ]);
    process
}

struct Console {
    system: &'static System,
    files: MockFileSystem,
    cheats: CheatService,
    event: KernelEvent,
}

static KEYS: AtomicU64 = AtomicU64::new(0);

impl Console {
    /// Starts an application like the process manager does, and waits a little.
    fn launch(&self) {
        simulation::add_process(application());
        self.system.game().process_id = Some(PROCESS);
        self.system.created.signal();
        sleep(TICK);
    }

    fn word(&self, address: u64) -> u32 {
        simulation::with_process(PROCESS, |process| {
            let bytes = process.bytes(address).unwrap();
            u32::from_le_bytes(bytes[..4].try_into().unwrap())
        })
    }

    fn set_word(&self, address: u64, value: u32) {
        simulation::with_process(PROCESS, |process| {
            process.bytes(address).unwrap()[..4].copy_from_slice(&value.to_le_bytes());
        });
    }

    fn is_debugged(&self) -> bool {
        simulation::with_process(PROCESS, |process| process.is_debugged())
    }
}

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

/// Removes the SD card, also after a failure.
struct SdCard;

impl Drop for SdCard {
    fn drop(&mut self) {
        ams_fs_client::unregister("sdmc");
    }
}

/// Runs a test on a console with the cheat manager.
fn with_console(options: Options, test: impl FnOnce(&Console) + Send + 'static) {
    // The version, the keys and the SD card are global, so only one test can run at a time.
    static GUARD: Mutex<()> = Mutex::new(());
    // Threads of an old simulation keep their memory.
    static MEMORY: [CheatMemory; 0x10] = [const { CheatMemory::new() }; 0x10];
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    let _guard = GUARD.lock().unwrap_or_else(PoisonError::into_inner);
    simulation::run(move || {
        set_target_firmware(TargetFirmware::CURRENT);
        KEYS.store(0, Ordering::Relaxed);
        ams_fs_client::set_enabled_auto_abort(false);
        let files = MockFileSystem::new();
        ams_fs_client::register("sdmc", Box::new(files.clone()), None).unwrap();
        let _sd_card = SdCard;

        let system = shared(System {
            game: Mutex::new(Game {
                is_cheat_enabled: true,
                module_count: 2,
                ..Game::default()
            }),
            created: KernelEvent::create(ClearMode::Auto).unwrap(),
        });
        let serve = |name| {
            let server = shared(ServerManager::<0, 2, 0x400, 0, 0>::new());
            let storage = shared(ThreadStorage::<0x8000>::new());
            let options = ThreadOptions::new(name, 11);
            storage.spawn(&options, || server.run()).unwrap();
            server
        };
        let connect = |server: &ServerManager<0, 2, 0x400, 0, 0>, object| {
            Session::new(server.connect(object).unwrap()).unwrap()
        };
        let services = serve("system");
        let object = Object::<dyn ams_pm::IDebugMonitorInterface>::from_static(system);
        let monitor = Session::new(services.connect(object).unwrap()).unwrap();
        let object = Object::<dyn ams_ldr::IDebugMonitorInterface>::from_static(system);
        let loader = Session::new(services.connect(object).unwrap()).unwrap();

        let manager = CheatManager::new(
            &MEMORY[NEXT.fetch_add(1, Ordering::Relaxed)],
            ams_pm::DebugMonitor::from_session(monitor),
            ams_ldr::DebugMonitor::from_session(loader),
            Box::new(|| Ok(KEYS.load(Ordering::Relaxed))),
            options,
        );
        let manager = shared(manager.unwrap());
        manager.start();
        let object = Object::<dyn ICheatInterface>::from_static(manager);
        let cheats = CheatService::from_session(connect(serve("dmnt"), object));

        test(&Console {
            system,
            files,
            event: cheats.process_event().unwrap(),
            cheats,
        });
    });
}

fn definition(opcodes: &[u32]) -> CheatDefinition {
    CheatDefinition::new(b"test", opcodes).unwrap()
}

/// Writes 7 to the main module at the offset.
fn store(offset: u32) -> CheatDefinition {
    definition(&[0x0400_0000, offset, 7])
}

#[test]
fn runs_the_cheats_of_a_new_application() {
    with_console(Options::default(), |console| {
        let cheats = b"{Setup}\n40010000 00000000 00000100\n[A]\n04010000 00001000 11223344\n\
                       [B]\n80000002 04000000 00001200 00000005 20000000";
        console.files.add(CHEATS, cheats);
        assert!(!console.cheats.has_process().unwrap());
        assert!(!console.event.try_wait());
        console.launch();

        assert_eq!(console.system.game().starts, [PROCESS]);
        assert!(console.event.try_wait());
        assert!(console.cheats.has_process().unwrap());
        let metadata = console.cheats.process_metadata().unwrap();
        assert_eq!(metadata.process_id, PROCESS);
        assert_eq!(metadata.program_id, ProgramId(PROGRAM));
        assert_eq!(metadata.main_nso_extents.base, MAIN);
        assert_eq!(metadata.main_nso_extents.size, 0x2000);
        assert_eq!(metadata.heap_extents.base, HEAP);
        assert_eq!(metadata.alias_extents.size, 0x1000_0000);
        assert_eq!(metadata.aslr_extents.base, RTLD);
        assert_eq!(metadata.main_nso_module_id[..2], [0xA0, 0xA1]);

        assert_eq!(console.word(DATA + 0x100), 0x1122_3344);
        assert_eq!(console.word(DATA + 0x200), 0);
        KEYS.store(2, Ordering::Relaxed);
        console.set_word(DATA + 0x100, 0);
        sleep(TICK);
        assert_eq!(console.word(DATA + 0x100), 0x1122_3344);
        assert_eq!(console.word(DATA + 0x200), 5);

        // The application goes on without exceptions for the debugger.
        let flags = simulation::with_process(PROCESS, |process| process.continue_flags());
        let expected = ContinueFlag::EXCEPTION_HANDLED | ContinueFlag::CONTINUE_ALL;
        assert_eq!(flags, Some(expected));
        assert!(console.word(COUNTER) > 0);
    });
}

#[test]
fn leaves_applications_alone_that_do_not_need_it() {
    let check = |prepare: fn(&Console)| {
        with_console(Options::default(), move |console| {
            console
                .files
                .add(CHEATS, b"[A]\n04000000 00001000 00000001");
            prepare(console);
            console.launch();
            assert_eq!(console.system.game().starts, [PROCESS], "it has to start");
            assert!(!console.is_debugged());
            assert!(!console.cheats.has_process().unwrap());
            assert!(!console.event.try_wait());
            assert_eq!(console.cheats.cheat_count(), Err(CHEAT_NOT_ATTACHED));
        });
    };
    check(|console| console.system.game().is_cheat_enabled = false);
    check(|console| console.system.game().module_count = 1);
    check(|console| {
        console.files.add(CHEATS, b"[A]\nnonsense");
    });
    check(|console| {
        console.files.add(TOGGLES, b"nonsense");
    });
}

#[test]
fn attaches_if_a_client_asks() {
    with_console(Options::default(), |console| {
        let cheats = &console.cheats;
        assert_eq!(cheats.force_open_process(), Err(CHEAT_NOT_ATTACHED));
        // The homebrew loader is one module, and it has no cheats.
        console.system.game().module_count = 1;
        console.launch();
        assert!(!cheats.has_process().unwrap());
        cheats.force_open_process().unwrap();
        assert!(console.event.try_wait());
        assert_eq!(
            cheats.process_metadata().unwrap().main_nso_extents.base,
            MAIN
        );
        assert_eq!(cheats.cheat_count(), Ok(0));
        // A second time changes nothing.
        cheats.force_open_process().unwrap();
        assert!(!console.event.try_wait());
        sleep(TICK);
        assert_eq!(console.system.game().starts, [PROCESS]);

        cheats.force_close_process().unwrap();
        assert!(console.event.try_wait());
        assert!(!cheats.has_process().unwrap());
        assert!(!console.is_debugged());
        // Closing without a process is fine too.
        cheats.force_close_process().unwrap();
        assert!(!console.event.try_wait());
        cheats.force_open_process().unwrap();
        assert!(cheats.has_process().unwrap());
    });
}

#[test]
fn accesses_memory() {
    with_console(Options::default(), |console| {
        let cheats = &console.cheats;
        console.launch();
        cheats.force_open_process().unwrap();

        // More than the server copies at once.
        let data: Vec<u8> = (0..0x2_1234_u32)
            .map(|index| ((index * 7) >> 3) as u8)
            .collect();
        cheats.write_memory(HEAP + 0x10, &data).unwrap();
        let mut copy = vec![0; data.len()];
        cheats.read_memory(HEAP + 0x10, &mut copy).unwrap();
        assert!(copy == data);
        let error = cheats.read_memory(HEAP + 0x2_0000, &mut copy);
        assert_eq!(error, Err(svc::INVALID_CURRENT_MEMORY));
        assert_eq!(cheats.read_memory(HEAP, &mut []), Err(CHEAT_NULL_BUFFER));
        assert_eq!(cheats.write_memory(HEAP, &[]), Err(CHEAT_NULL_BUFFER));

        let heap = cheats.query_memory(HEAP + 0x1234).unwrap();
        assert_eq!((heap.base_address, heap.size), (HEAP, 0x3_0000));
        assert_eq!(
            cheats.query_memory(0).unwrap().permission,
            MemoryPermission::NONE
        );

        assert_eq!(cheats.mapping_count(), Ok(3));
        let mut mappings = [MemoryInfo::default(); 8];
        assert_eq!(cheats.mappings(&mut mappings, 0), Ok(3));
        let addresses = mappings.map(|mapping| mapping.base_address);
        assert_eq!(addresses[..3], [MAIN, DATA, HEAP]);
        assert_eq!(cheats.mappings(&mut mappings[..1], 1), Ok(1));
        assert_eq!(mappings[0].base_address, DATA);
        assert_eq!(cheats.mappings(&mut mappings, 3), Ok(0));
        assert_eq!(cheats.mappings(&mut [], 0), Err(CHEAT_NULL_BUFFER));
    });
}

#[test]
fn changes_cheats() {
    with_console(Options::default(), |console| {
        let cheats = &console.cheats;
        assert_eq!(cheats.add_cheat(&store(0), true), Err(CHEAT_NOT_ATTACHED));
        console.launch();
        cheats.force_open_process().unwrap();

        assert_eq!(cheats.add_cheat(&store(0x1000), true), Ok(1));
        assert_eq!(cheats.add_cheat(&store(0x1010), false), Ok(2));
        assert_eq!(cheats.add_cheat(&store(0x1020), true), Ok(3));
        let words = || [0, 0x10, 0x20, 0x30].map(|offset| console.word(DATA + offset));
        sleep(TICK);
        assert_eq!(words(), [7, 0, 7, 0]);

        cheats.toggle_cheat(1).unwrap();
        cheats.toggle_cheat(2).unwrap();
        cheats.remove_cheat(3).unwrap();
        cheats.set_master_cheat(&store(0x1030)).unwrap();
        for offset in [0, 0x20] {
            console.set_word(DATA + offset, 0);
        }
        sleep(TICK);
        assert_eq!(words(), [0, 7, 0, 7]);

        assert_eq!(cheats.toggle_cheat(0), Err(CHEAT_CANNOT_DISABLE));
        for id in [3, 0x7F, 0x80, u32::MAX] {
            assert_eq!(cheats.toggle_cheat(id), Err(CHEAT_UNKNOWN_ID));
            assert_eq!(cheats.cheat(id).err(), Some(CHEAT_UNKNOWN_ID));
        }
        assert_eq!(cheats.remove_cheat(0x7F), Ok(()));
        assert_eq!(cheats.remove_cheat(0x80), Err(CHEAT_UNKNOWN_ID));

        assert_eq!(cheats.cheat_count(), Ok(3));
        let mut list = vec![CheatEntry::EMPTY; 4];
        assert_eq!(cheats.cheats(&mut list, 0), Ok(3));
        let describe = |cheat: &CheatEntry| (cheat.cheat_id, cheat.is_enabled());
        let found: Vec<_> = list[..3].iter().map(describe).collect();
        assert_eq!(found, [(0, true), (1, false), (2, true)]);
        assert_eq!(cheats.cheats(&mut list, 2), Ok(1));
        assert_eq!(list[0].definition, store(0x1010));
        assert_eq!(cheats.cheat(1).unwrap().definition, store(0x1000));
        assert_eq!(cheats.cheats(&mut [], 0), Err(CHEAT_NULL_BUFFER));

        let mut wrong = definition(&[]);
        assert_eq!(cheats.add_cheat(&wrong, true), Err(CHEAT_INVALID));
        wrong.num_opcodes = 0x101;
        assert_eq!(cheats.add_cheat(&wrong, true), Err(CHEAT_INVALID));
        assert_eq!(cheats.set_master_cheat(&wrong), Err(CHEAT_INVALID));
        for id in 3..0x80 {
            assert_eq!(cheats.add_cheat(&store(0x1000), false), Ok(id));
        }
        let error = cheats.add_cheat(&store(0x1000), false);
        assert_eq!(error, Err(CHEAT_OUT_OF_RESOURCE));
    });
}

#[test]
fn runs_no_cheats_if_they_are_too_long_together() {
    with_console(Options::default(), |console| {
        let cheats = &console.cheats;
        console.launch();
        cheats.force_open_process().unwrap();
        cheats.freeze_address(DATA + 0x10, 1).unwrap();
        let mut large = store(0x1000);
        large.num_opcodes = 0x100;
        for id in 1..=4 {
            assert_eq!(cheats.add_cheat(&large, true), Ok(id));
        }
        sleep(TICK);
        assert_eq!(console.word(DATA), 7);

        assert_eq!(cheats.add_cheat(&store(0x1000), true), Ok(5));
        console.set_word(DATA, 0);
        console.set_word(DATA + 0x10, 1);
        sleep(TICK);
        assert_eq!(console.word(DATA), 0);
        assert_eq!(console.word(DATA + 0x10), 0, "it is still frozen");

        cheats.toggle_cheat(2).unwrap();
        sleep(TICK);
        assert_eq!(console.word(DATA), 7);
    });
}

#[test]
fn freezes_addresses() {
    with_console(Options::default(), |console| {
        let cheats = &console.cheats;
        console.launch();
        cheats.force_open_process().unwrap();
        console.set_word(DATA, 0x1122_3344);
        console.set_word(DATA + 0x10, 0x5566_7788);

        assert_eq!(cheats.freeze_address(DATA + 0x10, 2), Ok(0x7788));
        assert_eq!(cheats.freeze_address(DATA, 4), Ok(0x1122_3344));
        let error = cheats.freeze_address(DATA, 1);
        assert_eq!(error, Err(FROZEN_ADDRESS_ALREADY_EXISTS));
        for width in [0, 3, 16] {
            let error = cheats.freeze_address(DATA + 4, width);
            assert_eq!(error, Err(FROZEN_ADDRESS_INVALID_WIDTH));
        }
        assert!(cheats.freeze_address(1, 1).is_err());

        console.set_word(DATA, 1);
        console.set_word(DATA + 0x10, 2);
        sleep(TICK);
        assert_eq!(console.word(DATA), 0x1122_3344);
        assert_eq!(console.word(DATA + 0x10), 0x7788);

        // A client that writes to the address changes the value.
        cheats.write_memory(DATA + 2, &[0xAA; 0x10]).unwrap();
        cheats.write_memory(DATA, &[0xBB]).unwrap();
        sleep(TICK);
        assert_eq!(console.word(DATA), 0x1122_33BB);
        assert_eq!(console.word(DATA + 0x10), 0xAAAA);

        assert_eq!(cheats.frozen_address_count(), Ok(2));
        let mut list = [FrozenAddressEntry::default(); 4];
        assert_eq!(cheats.frozen_addresses(&mut list, 0), Ok(2));
        assert_eq!(list.map(|entry| entry.address)[..2], [DATA, DATA + 0x10]);
        assert_eq!(cheats.frozen_addresses(&mut list, 1), Ok(1));
        assert_eq!(list[0], cheats.frozen_address(DATA + 0x10).unwrap());
        assert_eq!((list[0].value.value, list[0].value.width), (0xAAAA, 2));
        assert_eq!(cheats.frozen_addresses(&mut [], 0), Err(CHEAT_NULL_BUFFER));

        cheats.unfreeze_address(DATA).unwrap();
        assert_eq!(cheats.unfreeze_address(DATA), Err(FROZEN_ADDRESS_NOT_FOUND));
        assert_eq!(cheats.frozen_address(DATA), Err(FROZEN_ADDRESS_NOT_FOUND));
        console.set_word(DATA, 1);
        sleep(TICK);
        assert_eq!(console.word(DATA), 1);

        for index in 1..0x80 {
            cheats.freeze_address(HEAP + index, 1).unwrap();
        }
        let error = cheats.freeze_address(HEAP, 1);
        assert_eq!(error, Err(FROZEN_ADDRESS_OUT_OF_RESOURCE));

        cheats.force_close_process().unwrap();
        cheats.force_open_process().unwrap();
        assert_eq!(cheats.frozen_address_count(), Ok(0));
    });
}

#[test]
fn pauses_the_application() {
    with_console(Options::default(), |console| {
        let cheats = &console.cheats;
        console.launch();
        cheats.force_open_process().unwrap();
        sleep(TICK);
        let is_suspended = || {
            simulation::with_process(PROCESS, |process| process.thread(1).unwrap().is_suspended())
        };
        assert!(!is_suspended());
        cheats.pause_process().unwrap();
        sleep(TICK);
        assert!(is_suspended());
        // Cheats still run.
        cheats.add_cheat(&store(0x1000), true).unwrap();
        sleep(TICK);
        assert_eq!(console.word(DATA), 7);
        cheats.resume_process().unwrap();
        assert!(!is_suspended());

        // The application also continues when the service leaves it.
        cheats.pause_process().unwrap();
        cheats.force_close_process().unwrap();
        assert!(!is_suspended());

        // Cheats can do the same.
        cheats.force_open_process().unwrap();
        let pause = definition(&[0x8000_0001, 0xFF00_0000, 0x2000_0000]);
        let resume = definition(&[0x8000_0002, 0xFF10_0000, 0x2000_0000]);
        cheats.add_cheat(&pause, true).unwrap();
        cheats.add_cheat(&resume, true).unwrap();
        KEYS.store(1, Ordering::Relaxed);
        sleep(TICK);
        assert!(is_suspended());
        KEYS.store(2, Ordering::Relaxed);
        sleep(TICK);
        assert!(!is_suspended());
    });
}

#[test]
fn continues_new_threads() {
    with_console(Options::default(), |console| {
        console.launch();
        console.cheats.force_open_process().unwrap();
        sleep(TICK);
        for core in 0..4 {
            let count = console.word(COUNTER);
            let id = 0x10 + u64::from(core);
            simulation::with_process(PROCESS, |process| process.start_thread(thread(id, core)));
            sleep(TICK);
            assert_eq!(console.word(COUNTER), count + 1);
            let used = simulation::with_process(PROCESS, |process| process.continue_core());
            assert_eq!(used, Some(core));
        }
    });
}

#[test]
fn remembers_toggles_when_the_application_ends() {
    with_console(Options::default(), |console| {
        let cheats = &console.cheats;
        console
            .files
            .add(CHEATS, b"[A]\n04000000 00001000 00000001\n[B]\n20000000");
        console.files.add(TOGGLES, b"[A]\nfalse\n");
        console.launch();
        assert!(cheats.has_process().unwrap());
        assert!(!cheats.cheat(1).unwrap().is_enabled());
        cheats.toggle_cheat(1).unwrap();
        cheats.toggle_cheat(2).unwrap();
        cheats.set_static_register(5, 0x1234).unwrap();
        assert_eq!(cheats.static_register(5), Ok(0x1234));
        assert!(console.event.try_wait());

        simulation::with_process(PROCESS, |process| {
            process.exit(ProcessExitReason::EXIT_PROCESS);
        });
        console.system.game().process_id = None;
        sleep(TICK);
        assert!(console.event.try_wait());
        assert!(!cheats.has_process().unwrap());
        let toggles = console.files.get(TOGGLES).unwrap();
        assert_eq!(toggles, b"[A]\ntrue\n[B]\nfalse\n");
        assert_eq!(cheats.static_register(5), Err(CHEAT_NOT_ATTACHED));
    });
}

#[test]
fn saves_toggles_only_if_the_user_wants_that() {
    let files_after = |options: Options, is_saved: bool| {
        with_console(options, move |console| {
            console.files.add(CHEATS, b"[A]\n20000000");
            console.launch();
            let is_enabled = console.cheats.cheat(1).unwrap().is_enabled();
            assert_eq!(is_enabled, options.enables_cheats);
            console.cheats.force_close_process().unwrap();
            assert_eq!(console.files.get(TOGGLES).is_some(), is_saved);
        });
    };
    files_after(Options::default(), false);
    let options = Options {
        enables_cheats: false,
        always_saves_toggles: true,
    };
    files_after(options, true);
}

#[test]
fn logs_values() {
    with_console(Options::default(), |console| {
        const LOG: &str = "/atmosphere/cheat_vm_logs/00000005.log";
        console.launch();
        console.cheats.force_open_process().unwrap();
        let log = definition(&[0x4001_0000, 0, 0xABCD, 0xFFF8_5410]);
        console.cheats.add_cheat(&log, true).unwrap();
        sleep(TICK);
        assert_eq!(console.files.get(LOG), None, "only the user creates it");
        console.files.add(LOG, b"before\n");
        console.cheats.toggle_cheat(1).unwrap();
        console.cheats.toggle_cheat(1).unwrap();
        sleep(TICK);
        let text = console.files.get(LOG).unwrap();
        assert!(text.starts_with(b"before\n000000000000abcd\n"));
    });
}
