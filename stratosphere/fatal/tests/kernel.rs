// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The clients of `nx-services` over the kernel of this program.

mod common;

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

use ams_fatal_server::{Horizon, lend_image, open_fonts};
use ams_os::SharedMemory;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::sm;
use ams_sf::{
    ClientProcessId, Object, OutCopyHandle, OutMoveHandle, Result, ServerManager, TargetFirmware,
    interface,
};
use ams_svc_user::{MemoryPermission, manage_named_port, simulation};
use common::*;
use nx_services::bpc::BoardPowerControl;
use nx_services::pl::SharedFontType;
use nx_services::{ServiceManager, SystemVersion};
use nx_sf::{DeviceMemory, Kernel, Permission, TransferMemory, Transport};

const FONT_OFFSET: usize = 0x1230;
const FONT: &[u8] = b"not a real font";

interface! {
    trait IManager(0) => ManagerClient {
        [0] fn register(&self, client: ClientProcessId) -> Result;
        [1] fn session(&self, name: [u8; 8]) -> Result<OutMoveHandle>;
    }
}

interface! {
    trait IBoard(0) => BoardClient {
        [1] fn reboot(&self) -> Result;
        [14] fn power_button(&self) -> Result<u8>;
    }
}

interface! {
    trait IFonts(0) => FontsClient {
        [1] fn load_state(&self, font: u32) -> Result<u32>;
        [2] fn size(&self, font: u32) -> Result<u32>;
        [3] fn offset(&self, font: u32) -> Result<u32>;
        [4] fn memory(&self) -> Result<OutCopyHandle>;
    }
}

type Server = ServerManager<1, 6, 0x400>;

/// All services in one.
struct Console {
    server: &'static Server,
    memory: SharedMemory,
    reboots: AtomicUsize,
}

impl IManager for Console {
    fn register(&self, client: ClientProcessId) -> Result {
        assert_eq!(client.0, simulation::PROCESS_ID);
        Ok(())
    }

    fn session(&self, name: [u8; 8]) -> Result<OutMoveHandle> {
        // The console lives as long as the test.
        let console = CONSOLE.lock().unwrap().unwrap();
        let session = match &name {
            b"bpc\0\0\0\0\0" => {
                let object: Object<dyn IBoard> = Object::from_static(console);
                self.server.connect(object)
            }
            b"pl:u\0\0\0\0" => {
                let object: Object<dyn IFonts> = Object::from_static(console);
                self.server.connect(object)
            }
            _ => Err(sm::NOT_REGISTERED),
        };
        session.map(OutMoveHandle::from)
    }
}

impl IBoard for Console {
    fn reboot(&self) -> Result {
        self.reboots.fetch_add(1, Relaxed);
        Ok(())
    }

    fn power_button(&self) -> Result<u8> {
        Ok(1)
    }
}

impl IFonts for Console {
    fn load_state(&self, font: u32) -> Result<u32> {
        assert_eq!(font, SharedFontType::STANDARD.0);
        Ok(1)
    }

    fn size(&self, _: u32) -> Result<u32> {
        Ok(FONT.len() as u32)
    }

    fn offset(&self, _: u32) -> Result<u32> {
        Ok(FONT_OFFSET as u32)
    }

    fn memory(&self) -> Result<OutCopyHandle> {
        Ok(OutCopyHandle::Kept(self.memory.handle()))
    }
}

static CONSOLE: std::sync::Mutex<Option<&'static Console>> = std::sync::Mutex::new(None);

fn with_console(test: impl FnOnce(&'static Console, &mut ServiceManager<Horizon>)) {
    run(TargetFirmware::CURRENT, || {
        let own = MemoryPermission::READ_WRITE;
        let mut memory = SharedMemory::create(0x110_0000, own, MemoryPermission::READ).unwrap();
        let font = memory
            .map(own)
            .unwrap()
            .cast::<u8>()
            .wrapping_add(FONT_OFFSET);
        // SAFETY: The font is inside of the mapped memory, which nobody else uses yet.
        unsafe { font.copy_from_nonoverlapping(FONT.as_ptr(), FONT.len()) };

        let server: &Server = shared(ServerManager::new());
        let console = shared(Console {
            server,
            memory,
            reboots: AtomicUsize::new(0),
        });
        *CONSOLE.lock().unwrap() = Some(console);
        let port = manage_named_port(c"sm:", 1).unwrap().unwrap();
        let manager: Object<dyn IManager> = Object::from_static(console);
        server.register_object(port, manager);
        let storage = shared(ThreadStorage::<0x8000>::new());
        let thread = storage
            .spawn(&ThreadOptions::new("server", 16), || server.run())
            .unwrap();

        let version = SystemVersion::new(19, 0, 0).with_atmosphere(true);
        let mut services = ServiceManager::connect(Horizon, version).unwrap();
        test(console, &mut services);
        drop(services);
        server.request_stop();
        thread.join();
    });
}

#[test]
fn requests_go_through_the_kernel() {
    with_console(|console, services| {
        let handles = simulation::open_handles();
        let board = BoardPowerControl::open(services).unwrap();
        assert_eq!(board.power_button(), Ok(true));
        assert_eq!(board.reboot_system(), Ok(()));
        assert_eq!(console.reboots.load(Relaxed), 1);
        let missing = services.session("none").unwrap_err();
        assert_eq!(missing.raw(), sm::NOT_REGISTERED.raw());
        drop(board);
        // The server notices that the session is gone.
        ams_os::thread::sleep(ams_util::TimeSpan::from_millis(1));
        assert_eq!(simulation::open_handles(), handles);
    });
}

#[test]
fn fonts_come_from_the_system() {
    with_console(|_, services| {
        let fonts = open_fonts(services).unwrap();
        let font = fonts.shared_font_by_type(SharedFontType::STANDARD).unwrap();
        // SAFETY: Nothing changes the memory anymore.
        assert_eq!(unsafe { fonts.bytes(&font) }.unwrap(), FONT);
    });
}

#[test]
fn drivers_get_memory_that_is_set_aside() {
    run(TargetFirmware::CURRENT, || {
        let own = Permission::NONE;
        assert!(Horizon.create_transfer_memory(0x80_0000, own).is_err());
        let memory = Horizon.create_transfer_memory(0x4_0000, own).unwrap();
        assert_eq!(memory.size(), 0x4_0000);
        assert!(memory.address().is_multiple_of(0x1000));

        assert!(
            Horizon
                .allocate_device_memory(0x1000, 0x1000, false)
                .is_err()
        );
        let image = vec![7; 0x400].leak();
        let address = image.as_ptr().addr() as u64;
        lend_image(image);
        let memory = Horizon
            .allocate_device_memory(0x1000, 0x2_0000, false)
            .unwrap();
        assert_eq!((memory.address(), memory.size()), (address, 0x1000));
        assert!(memory.words().iter().all(|word| word.load(Relaxed) == 7));
        memory.flush(0..0x1000);
        // There is one image.
        assert!(
            Horizon
                .allocate_device_memory(0x1000, 0x1000, false)
                .is_err()
        );
    });
}

#[test]
fn threads_wait_for_words() {
    run(TargetFirmware::CURRENT, || {
        static WORD: AtomicU32 = AtomicU32::new(0);
        let storage = shared(ThreadStorage::<0x8000>::new());
        let wait = || {
            while WORD.load(Relaxed) == 0 {
                Horizon.wait_on(&WORD, 0);
            }
        };
        let thread = storage.spawn(&ThreadOptions::new("wait", 16), wait);
        let thread = thread.unwrap();
        ams_os::thread::sleep(ams_util::TimeSpan::from_millis(1));
        assert!(!thread.try_wait());
        WORD.store(1, Relaxed);
        Horizon.wake_all(&WORD);
        thread.join();
        // Another value means that the thread does not have to wait.
        Horizon.wait_on(&WORD, 0);
    });
}
