// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The client with a service that has the same shared memory.

#![allow(unsafe_code)]

use std::boxed::Box;
use std::vec::Vec;

use ams_common::TargetFirmware;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_os::{Mutex, SharedMemory, set_target_firmware};
use ams_sf::{
    AppletResourceUserId, ClientProcessId, InPointerArray, Object, OutCopyHandle, Result,
    ServerManager, Session,
};
use ams_svc::MemoryPermission;
use ams_svc_user::{Handle, simulation};

use crate::interface::{IAppletResource, IHidServer};
use crate::shared_memory::SIZE;
use crate::{Controllers, NOT_RUNNING};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Command {
    Styles(u32),
    Ids(Vec<u32>),
    Activate(Option<u32>),
}

struct Server {
    memory: Handle,
    commands: Mutex<Vec<Command>>,
}

impl Server {
    fn push(&self, client: ClientProcessId, user: AppletResourceUserId, command: Command) {
        assert_eq!((client.0, user.0), (simulation::PROCESS_ID, 0));
        self.commands.lock().push(command);
    }
}

struct AppletResource(Handle);

impl IAppletResource for AppletResource {
    fn get_shared_memory_handle(&self) -> Result<OutCopyHandle> {
        Ok(OutCopyHandle::Kept(self.0))
    }
}

impl IHidServer for Server {
    fn create_applet_resource(
        &self,
        client: ClientProcessId,
        user: AppletResourceUserId,
    ) -> Result<Object<dyn IAppletResource>> {
        assert_eq!((client.0, user.0), (simulation::PROCESS_ID, 0));
        Ok(Object::<dyn IAppletResource>::from_static(shared(
            AppletResource(self.memory),
        )))
    }

    fn set_supported_npad_style_set(
        &self,
        client: ClientProcessId,
        styles: u32,
        user: AppletResourceUserId,
    ) -> Result {
        self.push(client, user, Command::Styles(styles));
        Ok(())
    }

    fn set_supported_npad_id_type(
        &self,
        client: ClientProcessId,
        user: AppletResourceUserId,
        ids: InPointerArray<'_, u32>,
    ) -> Result {
        let ids = (0..ids.len()).filter_map(|index| ids.get(index)).collect();
        self.push(client, user, Command::Ids(ids));
        Ok(())
    }

    fn activate_npad(&self, client: ClientProcessId, user: AppletResourceUserId) -> Result {
        self.push(client, user, Command::Activate(None));
        Ok(())
    }

    fn activate_npad_with_revision(
        &self,
        client: ClientProcessId,
        revision: u32,
        user: AppletResourceUserId,
    ) -> Result {
        self.push(client, user, Command::Activate(Some(revision)));
        Ok(())
    }
}

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

/// The side of `hid` in the shared memory.
struct Memory(*mut [u8]);

impl Memory {
    fn write(&self, offset: usize, value: u64) {
        assert!(offset + 8 <= self.0.len());
        // SAFETY: The test keeps the memory mapped, and no other thread reads it now.
        unsafe {
            self.0
                .cast::<u64>()
                .wrapping_byte_add(offset)
                .write_volatile(value)
        };
    }

    /// Adds a state at the given place of the list of a controller.
    fn set(&self, npad: usize, tail: u64, buttons: u64, attributes: u32) {
        let states = 0x9A00 + npad * 0x5000 + 0x28 + 6 * 0x350;
        self.write(states + 0x10, tail);
        self.write(states + 0x18, 17.min(tail + 1));
        let state = states + 0x20 + tail as usize * 0x30;
        self.write(state, 100 + tail);
        self.write(state + 8, 100 + tail);
        self.write(state + 0x10, buttons);
        self.write(state + 0x28, u64::from(attributes) | 0xFFFF_FFFF << 32);
    }
}

fn with_hid(firmware: TargetFirmware, test: impl FnOnce(&Memory, &Server, Session)) {
    simulation::run(|| {
        set_target_firmware(firmware);
        let permission = MemoryPermission::READ_WRITE;
        let mut memory = SharedMemory::create(SIZE, permission, MemoryPermission::READ).unwrap();
        let mapped = Memory(memory.map(permission).unwrap());
        let hid = shared(Server {
            memory: memory.handle(),
            commands: Mutex::new(Vec::new()),
        });
        let server: &'static ServerManager<0, 3, 0x400> = shared(ServerManager::new());
        let storage = shared(ThreadStorage::<0x4000>::new());
        let thread = storage.spawn(&ThreadOptions::new("server", 16), || server.run());
        let session = server.connect(Object::<dyn IHidServer>::from_static(hid));
        test(&mapped, hid, Session::new(session.unwrap()).unwrap());
        server.request_stop();
        thread.unwrap().join();
        set_target_firmware(TargetFirmware::CURRENT);
    });
}

#[test]
fn buttons_of_all_connected_controllers_count() {
    with_hid(TargetFirmware::CURRENT, |memory, _, session| {
        let controllers = Controllers::new();
        assert_eq!(controllers.keys_held_with(|| None), Err(NOT_RUNNING));
        assert_eq!(controllers.keys_held_with(|| Some(session)), Ok(0));

        let held = || {
            let opened_again = || panic!("hid is open already");
            controllers.keys_held_with(opened_again).unwrap()
        };
        memory.set(0, 0, 0x1, 1);
        assert_eq!(held(), 0x1);
        // The console itself comes after the eight players, and only the last state counts.
        memory.set(8, 3, 0x80, 1);
        memory.set(8, 4, 0x40, 0x3F);
        memory.set(7, 16, 0x8_0000_0000, 1);
        assert_eq!(held(), 0x8_0000_0041);
        // Not connected, although it is wired.
        memory.set(0, 1, 0x1, 2);
        assert_eq!(held(), 0x8_0000_0040);
        // `HidNpadIdType_Other` does not count.
        memory.set(9, 0, 0x2, 1);
        assert_eq!(held(), 0x8_0000_0040);
    });
}

#[test]
fn all_controllers_get_enabled() {
    for (firmware, revision) in [
        (TargetFirmware::V4_1_0, None),
        (TargetFirmware::V5_0_0, Some(1)),
        (TargetFirmware::V6_0_0, Some(2)),
        (TargetFirmware::V7_0_1, Some(2)),
        (TargetFirmware::V8_0_0, Some(3)),
        (TargetFirmware::V17_0_1, Some(3)),
        (TargetFirmware::V18_0_0, Some(5)),
    ] {
        with_hid(firmware, |_, hid, session| {
            let held = Controllers::new().keys_held_with(|| Some(session));
            assert_eq!(held, Ok(0));
            let expected = [
                Command::Activate(revision),
                Command::Ids([0, 1, 2, 3, 4, 5, 6, 7, 0x20].into()),
                Command::Styles(0x2000_001F),
            ];
            assert_eq!(*hid.commands.lock(), expected);
        });
    }
}
