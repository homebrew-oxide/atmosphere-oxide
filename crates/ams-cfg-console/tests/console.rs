// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Reads the buttons with a running service manager and a `hid` without controllers.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use ams_cfg::Console;
use ams_cfg_console::RemoteConsole;
use ams_ncm_types::{ProgramId, SystemAppletId, SystemProgramId};
use ams_os::SharedMemory;
use ams_results::Result;
use ams_sf::{
    AppletResourceUserId, ClientProcessId, InPointerArray, Object, OutCopyHandle, ServerManager,
    interface,
};
use ams_sm::{ServiceManager, ServiceName};
use ams_sm_mock::{MockServices, spawn};
use ams_svc::MemoryPermission;
use ams_svc_user::{Handle, simulation};

interface! {
    trait IHidServer(0) => HidServerClient {
        [0] fn create_applet_resource(&self, client: ClientProcessId, user: AppletResourceUserId)
            -> Result<Object<dyn IAppletResource>>;
        [100] fn set_supported_npad_style_set(
            &self,
            client: ClientProcessId,
            styles: u32,
            user: AppletResourceUserId,
        ) -> Result;
        [102] fn set_supported_npad_id_type(
            &self,
            client: ClientProcessId,
            user: AppletResourceUserId,
            ids: InPointerArray<'_, u32>,
        ) -> Result;
        [109] fn activate_npad_with_revision(
            &self,
            client: ClientProcessId,
            revision: u32,
            user: AppletResourceUserId,
        ) -> Result;
    }
}

interface! {
    trait IAppletResource(0) => AppletResourceClient {
        [0] fn get_shared_memory_handle(&self) -> Result<OutCopyHandle>;
    }
}

static SERVICES: MockServices = MockServices::new();
static SERVER: ServerManager<1, 4, 0x400> = ServerManager::new();
static HID: Hid = Hid {
    memory: AtomicU32::new(0),
    opened: AtomicU32::new(0),
};
static IS_LAUNCHED: AtomicBool = AtomicBool::new(false);

struct Hid {
    memory: AtomicU32,
    opened: AtomicU32,
}

impl IHidServer for Hid {
    fn create_applet_resource(
        &self,
        _: ClientProcessId,
        _: AppletResourceUserId,
    ) -> Result<Object<dyn IAppletResource>> {
        self.opened.fetch_add(1, Ordering::Relaxed);
        Ok(Object::<dyn IAppletResource>::from_static(&HID))
    }

    fn set_supported_npad_style_set(
        &self,
        _: ClientProcessId,
        _: u32,
        _: AppletResourceUserId,
    ) -> Result {
        Ok(())
    }

    fn set_supported_npad_id_type(
        &self,
        _: ClientProcessId,
        _: AppletResourceUserId,
        _: InPointerArray<'_, u32>,
    ) -> Result {
        Ok(())
    }

    fn activate_npad_with_revision(
        &self,
        _: ClientProcessId,
        _: u32,
        _: AppletResourceUserId,
    ) -> Result {
        Ok(())
    }
}

impl IAppletResource for Hid {
    fn get_shared_memory_handle(&self) -> Result<OutCopyHandle> {
        let memory = Handle(self.memory.load(Ordering::Relaxed));
        Ok(OutCopyHandle::Kept(memory))
    }
}

fn has_launched(program_id: ProgramId) -> bool {
    program_id == SystemProgramId::HID.into() && IS_LAUNCHED.load(Ordering::Relaxed)
}

#[test]
fn hid_opens_after_it_was_launched() {
    simulation::run(|| {
        SERVICES.start();
        let services = ServiceManager::open().unwrap();
        let console = RemoteConsole::new(&services, has_launched);

        // The service does not exist yet, so a request for it would wait forever.
        assert_eq!(console.keys_held(), Err(ams_hid::NOT_RUNNING));
        assert!(!console.has_launched_boot_program(SystemProgramId::HID.into()));

        let permission = MemoryPermission::READ_WRITE;
        let memory = SharedMemory::create(0x40000, permission, MemoryPermission::READ).unwrap();
        HID.memory.store(memory.handle().0, Ordering::Relaxed);
        let port = services.register_service(ServiceName::new("hid"), 1, false);
        SERVER.register_object(port.unwrap(), Object::<dyn IHidServer>::from_static(&HID));
        let server = spawn(|| SERVER.run());
        assert_eq!(console.keys_held(), Err(ams_hid::NOT_RUNNING));

        IS_LAUNCHED.store(true, Ordering::Relaxed);
        assert!(console.has_launched_boot_program(SystemProgramId::HID.into()));
        assert!(!console.has_launched_boot_program(SystemAppletId::QLAUNCH.into()));
        assert_eq!(HID.opened.load(Ordering::Relaxed), 0);
        for _ in 0..2 {
            assert_eq!(console.keys_held(), Ok(0));
        }
        assert_eq!(HID.opened.load(Ordering::Relaxed), 1);

        drop(console);
        SERVER.request_stop();
        server.join();
    });
}
