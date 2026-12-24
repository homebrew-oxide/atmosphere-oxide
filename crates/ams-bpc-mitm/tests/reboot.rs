// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Clients of `bpc` and `bpc:ams` restart the console.

use std::sync::atomic::Ordering::Relaxed;

use ams_bpc_mitm::{AMS_MODULE, AtmosphereInterfaceClient, MODULE};
use ams_common::FatalErrorContext;
use ams_mitm_core::*;
use ams_mitm_mock::{KEY_SOURCES, MockConsole};
use ams_ncm_types::SystemProgramId;
use ams_os::{Mutex, thread};
use ams_sf::*;
use ams_sm::{MitmProcessInfo, OverrideFlags, OverrideStatus, ServiceName};
use ams_sm_mock::{MockServices, spawn};
use ams_svc_user::{connect_to_named_port, simulation};
use ams_util::TimeSpan;

const NAME: ServiceName = ServiceName::new("bpc");

interface! {
    trait IReal(0) => RealClient {
        [0] fn shutdown_system(&self) -> Result;
        [1] fn reboot_system(&self) -> Result;
        [2] fn wakeup_reason(&self) -> Result<u32>;
    }
}

#[derive(Default)]
struct Real {
    calls: Mutex<Vec<u32>>,
}

impl IReal for Real {
    fn shutdown_system(&self) -> Result {
        self.calls.lock().push(0);
        Ok(())
    }

    fn reboot_system(&self) -> Result {
        self.calls.lock().push(1);
        Ok(())
    }

    fn wakeup_reason(&self) -> Result<u32> {
        Ok(7)
    }
}

fn client(program_id: SystemProgramId) -> MitmProcessInfo {
    MitmProcessInfo {
        process_id: 0x80,
        program_id: program_id.0,
        ..MitmProcessInfo::default()
    }
}

/// Waits until the port is there, because the modules start at the same time as the test.
fn connect_to_ams() -> AtmosphereInterfaceClient<Session> {
    loop {
        match connect_to_named_port(c"bpc:ams") {
            Ok(session) => return Session::new(session).unwrap().into(),
            Err(_) => thread::sleep(TimeSpan::from_millis(1)),
        }
    }
}

fn payload(console: &MockConsole) -> Vec<u8> {
    let words = console.reboot_payload().unwrap();
    let words = words.iter().map(|word| word.load(Relaxed).to_ne_bytes());
    words.flatten().collect()
}

#[test]
fn restarts_the_console() {
    static MANAGER: MockServices = MockServices::new();
    static SERVER: ServerManager<1, 4> = ServerManager::new();
    let console: &'static MockConsole = Box::leak(Box::new(MockConsole::new()));
    let real: &'static Real = Box::leak(Box::default());

    simulation::run(|| {
        MANAGER.start();
        MANAGER.serve(NAME, &SERVER, Object::<dyn IReal>::from_static(real));
        set_up(console, KEY_SOURCES);
        let modules = spawn(|| run_modules(&[&MODULE, &AMS_MODULE]));
        core::mem::forget(modules);

        // The first payload starts the initialization, and the file on the SD card is not there.
        let ams = connect_to_ams();
        ams.set_reboot_payload(b"first").unwrap();
        wait_initialized();
        assert_eq!(payload(console)[..8], *b"first\xCC\xCC\xCC");
        let boot = [b"second".as_slice(), &[1; 0x1000]].concat();
        ams.set_reboot_payload(&boot).unwrap();
        let expected = [
            &boot[..],
            &vec![0xCC; reboot::PAYLOAD_MAX_SIZE - boot.len()],
        ]
        .concat();
        assert!(payload(console) == expected);

        for program in [
            SystemProgramId::AM,
            SystemProgramId::OMM,
            SystemProgramId::FATAL,
        ] {
            let client = RealClient::from(MANAGER.connect_as(NAME, client(program)));
            client.reboot_system().unwrap();
            assert_eq!(client.wakeup_reason(), Ok(7));
        }
        let mut homebrew = client(SystemProgramId::NS);
        homebrew.override_status = OverrideStatus {
            keys_held: 0,
            flags: OverrideFlags::HBL,
        };
        let client_of_homebrew = RealClient::from(MANAGER.connect_as(NAME, homebrew));
        client_of_homebrew.shutdown_system().unwrap();
        assert_eq!(console.reboots(), [RebootTarget::IramPayload; 3]);
        assert_eq!(console.shutdowns(), 1);
        assert_eq!(*real.calls.lock(), []);

        // Everything but the payload is empty.
        let iram = console.iram();
        assert!(iram[0x1_0000..][..expected.len()] == expected);
        assert!(iram[..0x1_0000].iter().all(|&byte| byte == 0xCC));
        let end = 0x1_0000 + expected.len();
        assert!(iram[end..].iter().all(|&byte| byte == 0xCC));

        // Other programs restart the console themselves.
        let other = RealClient::from(MANAGER.connect_as(NAME, client(SystemProgramId::NS)));
        other.reboot_system().unwrap();
        other.shutdown_system().unwrap();
        assert_eq!(*real.calls.lock(), [1, 0]);

        let mut context: FatalErrorContext = bytemuck::Zeroable::zeroed();
        context.magic = FatalErrorContext::MAGIC;
        context.program_id = 0x0100_0000_0000_1234;
        context.tls = [0x5A; FatalErrorContext::THREAD_LOCAL_SIZE];
        ams.reboot_to_fatal_error(&context).unwrap();
        assert_eq!(console.reboots().last(), Some(&RebootTarget::FatalError));
        let iram = console.iram();
        let report = bytemuck::bytes_of(&context);
        assert!(iram[0x3_E000..][..report.len()] == *report);
        let end = 0x3_E000 + report.len();
        assert!(iram[end..].iter().all(|&byte| byte == 0xCC));
        assert!(iram[0x1_0000..][..expected.len()] == expected);
    });
}
