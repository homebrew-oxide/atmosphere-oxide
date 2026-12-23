// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A module with a small service.

use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_os::{ClearMode, KernelEvent, Mutex, set_target_firmware};
use ams_psc::*;
use ams_results::sf;
use ams_sf::*;
use ams_sm::{IUserInterface, MitmProcessInfo, ServiceManager, ServiceName};
use ams_svc_user::{OwnedHandle, connect_to_port, create_port, manage_named_port, simulation};

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn spawn(main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage = shared(ThreadStorage::<0x4000>::new());
    storage
        .spawn(&ThreadOptions::new("test", 16), main)
        .unwrap()
}

/// Knows one service.
struct Services(OwnedHandle);

impl IUserInterface for Services {
    fn register_client(&self, _: ClientProcessId) -> Result {
        Ok(())
    }
    fn detach_client(&self, _: ClientProcessId) -> Result {
        Ok(())
    }
    fn get_service(&self, name: ServiceName) -> Result<OutMoveHandle> {
        assert_eq!(name, ServiceName::new("psc:m"));
        connect_to_port(self.0.raw()).map(Into::into)
    }
    fn register_service(&self, _: ServiceName, _: u32, _: bool) -> Result<OutMoveHandle> {
        Err(sf::NOT_SUPPORTED)
    }
    fn unregister_service(&self, _: ServiceName) -> Result {
        Err(sf::NOT_SUPPORTED)
    }
    fn install_mitm(&self, _: ServiceName) -> Result<(OutMoveHandle, OutMoveHandle)> {
        Err(sf::NOT_SUPPORTED)
    }
    fn uninstall_mitm(&self, _: ServiceName) -> Result {
        Err(sf::NOT_SUPPORTED)
    }
    fn acknowledge_mitm_session(&self, _: ServiceName) -> Result<(MitmProcessInfo, OutMoveHandle)> {
        Err(sf::NOT_SUPPORTED)
    }
    fn has_mitm(&self, _: ServiceName) -> Result<bool> {
        Err(sf::NOT_SUPPORTED)
    }
    fn wait_mitm(&self, _: ServiceName) -> Result {
        Err(sf::NOT_SUPPORTED)
    }
    fn declare_future_mitm(&self, _: ServiceName) -> Result {
        Err(sf::NOT_SUPPORTED)
    }
    fn clear_future_mitm(&self, _: ServiceName) -> Result {
        Err(sf::NOT_SUPPORTED)
    }
    fn has_service(&self, _: ServiceName) -> Result<bool> {
        Err(sf::NOT_SUPPORTED)
    }
    fn wait_service(&self, _: ServiceName) -> Result {
        Err(sf::NOT_SUPPORTED)
    }
}

#[derive(Default)]
struct State {
    event: Option<KernelEvent>,
    module: Option<(PmModuleId, Vec<u8>)>,
    acknowledged: Vec<Option<PmState>>,
}

struct Module;
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(run: impl FnOnce(&mut State) -> R) -> R {
    run(STATE.lock().get_or_insert_default())
}

impl IPmModule for Module {
    fn initialize(&self, id: PmModuleId, dependencies: InBuffer<'_>) -> Result<OutCopyHandle> {
        let mut ids = vec![0; dependencies.len()];
        dependencies.copy_to(&mut ids);
        with_state(|state| {
            state.module = Some((id, ids));
            let event = state.event.insert(KernelEvent::create(ClearMode::Manual)?);
            Ok(OutCopyHandle::Kept(event.readable().unwrap()))
        })
    }

    fn get_request(&self) -> Result<(PmState, u32)> {
        Ok((PmState::SLEEP_READY, 0x8000_0001))
    }

    fn acknowledge(&self) -> Result {
        with_state(|state| state.acknowledged.push(None));
        Ok(())
    }

    fn finalize(&self) -> Result {
        with_state(|state| state.module = None);
        Ok(())
    }

    fn acknowledge_ex(&self, value: PmState) -> Result {
        with_state(|state| state.acknowledged.push(Some(value)));
        Ok(())
    }
}

struct Service;

impl IPmService for Service {
    fn initialize(&self) -> Result<Object<dyn IPmModule>> {
        Ok(Object::<dyn IPmModule>::from_static(&Module))
    }
}

#[test]
fn a_module_prepares_for_sleep() {
    for firmware in [TargetFirmware::V5_0_0, TargetFirmware::V5_1_0] {
        simulation::run(|| {
            set_target_firmware(firmware);
            let (port, client) = create_port(2, false, None).unwrap();
            let server = shared(ServerManager::<1, 2>::new());
            server.register_object(port, Object::<dyn IPmService>::from_static(&Service));
            let manager = shared(TipcServer::<1, 2>::new());
            let port = manage_named_port(c"sm:", 2).unwrap().unwrap();
            let services = Object::<dyn IUserInterface>::from_static(shared(Services(client)));
            manager.register_object(0, port, services);
            let threads = [spawn(|| server.run()), spawn(|| manager.run(0))];

            let services = ServiceManager::open().unwrap();
            let dependencies = [PmModuleId::GPIO, PmModuleId::I2C_PCV];
            let module =
                PmModule::open(&services, PmModuleId::USB, &dependencies, ClearMode::Auto).unwrap();
            assert_eq!(module.id(), PmModuleId::USB);
            let expected = (PmModuleId(4), vec![9, 0, 0, 0, 13, 0, 0, 0]);
            assert_eq!(with_state(|state| state.module.clone()), Some(expected));

            assert!(!module.event().try_wait());
            with_state(|state| state.event.as_ref().unwrap().signal());
            module.event().wait();
            assert_eq!(module.request(), Ok((PmState::SLEEP_READY, 0x8000_0001)));
            assert_eq!(module.acknowledge(PmState::SLEEP_READY), Ok(()));
            // Older systems do not have the command with the state.
            let state = (firmware >= TargetFirmware::V5_1_0).then_some(PmState::SLEEP_READY);
            assert_eq!(with_state(|state| state.acknowledged.clone()), [state]);
            assert_eq!(module.finalize(), Ok(()));
            assert_eq!(with_state(|state| state.module.clone()), None);

            drop(services);
            server.request_stop();
            manager.request_stop();
            threads.into_iter().for_each(JoinHandle::join);
            *STATE.lock() = None;
            manage_named_port(c"sm:", 0).unwrap();
            set_target_firmware(TargetFirmware::CURRENT);
        });
    }
}
