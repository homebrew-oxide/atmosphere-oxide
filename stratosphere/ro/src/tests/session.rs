// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The services over real sessions.

use ams_ldr::ModuleInfo;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::ro;
use ams_ro::{DebugMonitor, IDebugMonitorInterface, IRoInterface, NrrKind, RoInterfaceClient};
use ams_sf::{
    ClientProcessId, CopyHandle, Object, ObjectPool, SendProcessId, ServerManager, Session,
};
use ams_svc_user::{InfoType, simulation};

use super::console::*;
use super::*;
use crate::{DebugMonitorService, RoService};

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn new_modules() -> &'static Modules {
    shared(Modules::new(Console::new(), MODULI))
}

#[test]
fn a_client_loads_a_module() {
    run(|| {
        let modules = new_modules();
        let sessions: &'static ObjectPool<RoService<Console>, 1> = shared(ObjectPool::new());
        let server: &'static ServerManager<0, 2> = shared(ServerManager::new());
        let storage = shared(ThreadStorage::<0x8000>::new());
        let thread = storage.spawn(&ThreadOptions::new("server", 16), || server.run());
        let object = sessions.insert::<dyn IRoInterface>(RoService::new(modules, NrrKind::USER));
        let session = server.connect(object.unwrap()).unwrap();
        let client = RoInterfaceClient::from(Session::new(session).unwrap());
        let monitor =
            Object::<dyn IDebugMonitorInterface>::from_static(shared(DebugMonitorService(modules)));
        let monitor = Session::new(server.connect(monitor).unwrap()).unwrap();
        let monitor = DebugMonitor::from_session(monitor);

        let (file, own) = (module(1), simulation::PROCESS_ID);
        let list = list(&[hash(&file)]);
        modules.system().write(LIST, &list);
        modules.system().write(FILE, &file);
        let register = || client.register_module_info(SendProcessId, LIST, list.len() as u64);
        assert_eq!(register(), Err(ro::INVALID_PROCESS));

        simulation::set_info(InfoType::PROGRAM_ID, 0, PROGRAM);
        add_process(OtherProcess::new(PROCESS, PROGRAM, "other"));
        let other = process_handle(PROCESS);
        let result = client.register_process_handle(SendProcessId, other.raw());
        assert_eq!(result, Err(ro::INVALID_PROCESS));
        let process = ams_svc_user::Handle::CURRENT_PROCESS;
        client
            .register_process_handle(SendProcessId, process)
            .unwrap();
        let result = client.register_process_handle(SendProcessId, process);
        assert_eq!(result, Err(ro::INVALID_SESSION));

        register().unwrap();
        let size = (BSS * PAGE) as u64;
        let address = client
            .map_manual_load_module_memory(SendProcessId, FILE, file.len() as u64, VARIABLES, size)
            .unwrap();
        let mut infos = [ModuleInfo::default(); 3];
        assert_eq!(monitor.process_modules(&mut infos, PROCESS), Ok(0));
        assert_eq!(monitor.process_modules(&mut infos, own), Ok(1));
        assert_eq!(infos[0].module_id[..2], [1, 0]);
        assert_eq!(infos[0].address, address);
        assert_eq!(infos[0].size, file.len() as u64 + size);
        assert_eq!(monitor.process_modules(&mut [], own), Ok(0));

        client
            .unmap_manual_load_module_memory(SendProcessId, address)
            .unwrap();
        client.unregister_module_info(SendProcessId, LIST).unwrap();
        register().unwrap();
        assert!(!modules.system().is_heap_free());

        // The end of the session ends everything.
        drop((client, monitor));
        server.request_stop();
        thread.unwrap().join();
        assert!(modules.system().is_heap_free());
    });
}

#[test]
fn sessions_belong_to_one_process() {
    run(|| {
        let modules = new_modules();
        for id in 1..=4 {
            add_process(OtherProcess::new(id, PROGRAM, "loads"));
        }
        let register = |service: &RoService<Console>, client, process| {
            let process = CopyHandle(Some(process_handle(process)));
            service.register_process_handle(ClientProcessId(client), process)
        };
        let new = || RoService::new(modules, NrrKind::USER);
        let (first, second, third) = (new(), new(), new());
        let nothing = CopyHandle(None);
        let result = first.register_process_handle(ClientProcessId(1), nothing);
        assert_eq!(result, Err(ro::INVALID_PROCESS));
        assert_eq!(register(&first, 1, 2), Err(ro::INVALID_PROCESS));
        assert_eq!(register(&first, 1, 1), Ok(()));
        assert_eq!(register(&second, 1, 1), Err(ro::INVALID_SESSION));
        assert_eq!(register(&second, 2, 2), Ok(()));
        assert_eq!(register(&third, 3, 3), Ok(()));
        let result = first.unregister_module_info(ClientProcessId(2), LIST);
        assert_eq!(result, Err(ro::INVALID_PROCESS));
        let result = first.unregister_module_info(ClientProcessId(1), LIST);
        assert_eq!(result, Err(ro::NOT_REGISTERED));

        // A session that another process gets forgets the first one.
        drop(third);
        assert_eq!(register(&first, 4, 4), Ok(()));
        assert_eq!(register(&new(), 1, 1), Ok(()));
        assert_eq!(register(&new(), 1, 1), Ok(()));
    });
}

#[test]
fn plugins_use_the_lists_of_another_program() {
    run(|| {
        let modules = new_modules();
        add_process(OtherProcess::new(1, 0x0100_0000_0000_003B, "jit"));
        add_process(OtherProcess::new(2, PROGRAM, "application"));
        let plugin = list_with(&[], |header| header.kind = NrrKind::JIT_PLUGIN);
        modules.system().write(LIST, &plugin);
        let client = ClientProcessId(1);
        let size = plugin.len() as u64;
        for (kind, result) in [
            (NrrKind::JIT_PLUGIN, Ok(())),
            // The other service does not look at the kind for this command.
            (NrrKind::USER, Ok(())),
        ] {
            let service = RoService::new(modules, kind);
            let handle = |id| CopyHandle(Some(process_handle(id)));
            service.register_process_handle(client, handle(1)).unwrap();
            let register = |process| {
                service.register_module_info_with_user_process_handle(client, LIST, size, process)
            };
            assert_eq!(register(CopyHandle(None)), Err(ro::INVALID_NRR));
            assert_eq!(register(handle(1)), Err(ro::INVALID_NRR));
            assert_eq!(register(handle(2)), result);
        }
    });
}
