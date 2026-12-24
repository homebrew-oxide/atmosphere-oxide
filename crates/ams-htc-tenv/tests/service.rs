// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_htc_tenv::*;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::{os, sf};
use ams_sf::{Object, ObjectPool, SendProcessId, ServerManager, Session};
use ams_svc_user::simulation::run;

type Server = ServerManager<0, 3>;

#[test]
fn clients_get_objects_without_variables() {
    static OBJECTS: ObjectPool<Service, 1> = ObjectPool::new();
    static MANAGER: ServiceManager<1> = ServiceManager::new(&OBJECTS);
    run(|| {
        let server: &'static Server = Box::leak(Box::new(Server::new()));
        let storage = Box::leak(Box::new(ThreadStorage::<0x4000>::new()));
        let thread = storage.spawn(&ThreadOptions::new("server", 16), || server.run());
        {
            let object = Object::<dyn IServiceManager>::from_static(&MANAGER);
            let session = Session::new(server.connect(object).unwrap()).unwrap();
            let manager = ServiceManagerClient::from(&session);
            let service = manager
                .get_service_interface(SendProcessId)
                .unwrap()
                .unwrap();
            let full = manager.get_service_interface(SendProcessId);
            assert_eq!(full.unwrap_err(), os::OUT_OF_MEMORY);
            let name = VariableName([b'A'; 0x40]);
            let result = service.get_variable(&mut [0; 8], name);
            assert_eq!(result, Err(sf::NOT_SUPPORTED));
            assert_eq!(service.get_variable_length(name), Err(sf::NOT_SUPPORTED));
            let result = service.wait_until_variable_available(1);
            assert_eq!(result, Err(sf::NOT_SUPPORTED));
        }
        server.request_stop();
        thread.unwrap().join();
    });
}
