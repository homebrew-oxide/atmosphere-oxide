// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::sync::Mutex;

use ams_nim::{INetworkInstallManager, NetworkInstallManager, SystemUpdateTaskId};
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::{Result, sf};
use ams_sf::{MapAlias, Object, OutArray, ServerManager, Session};
use ams_svc_user::simulation;
use ams_util::Uuid;

const fn task(number: u8) -> SystemUpdateTaskId {
    SystemUpdateTaskId::new(Uuid([number; 16]))
}

struct Downloads(Mutex<Vec<SystemUpdateTaskId>>);

impl INetworkInstallManager for Downloads {
    fn destroy_system_update_task(&self, id: SystemUpdateTaskId) -> Result {
        let mut tasks = self.0.lock().unwrap();
        let index = tasks.iter().position(|task| *task == id);
        tasks.remove(index.ok_or(sf::NOT_SUPPORTED)?);
        Ok(())
    }

    fn list_system_update_task(
        &self,
        mut ids: OutArray<'_, SystemUpdateTaskId, MapAlias>,
    ) -> Result<i32> {
        Ok(ids.copy_from(&self.0.lock().unwrap()) as i32)
    }
}

static DOWNLOADS: Downloads = Downloads(Mutex::new(Vec::new()));
static SERVER: ServerManager<1, 1, 0x400> = ServerManager::new();
static THREAD: ThreadStorage<0x4000> = ThreadStorage::new();

#[test]
fn programs_can_list_and_destroy_tasks() {
    simulation::run(|| {
        let thread = THREAD.spawn(&ThreadOptions::new("server", 16), || SERVER.run());
        DOWNLOADS.0.lock().unwrap().extend([task(1), task(2)]);
        let object = Object::<dyn INetworkInstallManager>::from_static(&DOWNLOADS);
        let session = Session::new(SERVER.connect(object).unwrap()).unwrap();
        let service = NetworkInstallManager::from(session);

        let mut ids = [SystemUpdateTaskId::INVALID; 3];
        assert_eq!(service.list_system_update_task(&mut ids), Ok(2));
        assert_eq!(ids, [task(1), task(2), SystemUpdateTaskId::INVALID]);
        assert_eq!(service.list_system_update_task(&mut ids[..1]), Ok(1));
        service.destroy_system_update_task(task(1)).unwrap();
        let result = service.destroy_system_update_task(task(1));
        assert_eq!(result, Err(sf::NOT_SUPPORTED));
        assert_eq!(service.list_system_update_task(&mut ids), Ok(1));
        assert_eq!(ids[0], task(2));

        drop(service);
        SERVER.request_stop();
        thread.unwrap().join();
    });
}
