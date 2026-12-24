// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The two services over sessions.

mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};

use ams_fatal::{
    CpuContext, HashedTraceContext, IPrivateService, IService, Policy, PrivateServiceClient,
    ServiceClient, aarch64,
};
use ams_fatal_server::Config;
use ams_ncm_types::{ProgramId, SystemProgramId};
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_os::{ClearMode, KernelEvent};
use ams_results::{err, fatal};
use ams_sf::{ClientProcessId, Object, SendProcessId, ServerManager, Session, TargetFirmware};
use ams_svc_user::simulation;
use common::*;

const OWN_PROGRAM: ProgramId = ProgramId(0x0100_0000_0000_0042);

struct Fixture {
    lab: &'static Lab,
    user: ServiceClient<Session>,
    private: PrivateServiceClient<Session>,
}

fn with_clients(config: Config, test: impl FnOnce(&Fixture)) {
    run(TargetFirmware::CURRENT, || {
        let service = service(config);
        let server = shared(ServerManager::<0, 2>::new());
        let storage = shared(ThreadStorage::<0x8000>::new());
        let thread = storage
            .spawn(&ThreadOptions::new("server", 16), || server.run())
            .unwrap();

        let user: Object<dyn IService> = Object::from_static(service);
        let private: Object<dyn IPrivateService> = Object::from_static(service);
        let session = |handle: ams_sf::Result<_>| Session::new(handle.unwrap()).unwrap();
        let fixture = Fixture {
            lab: service.system(),
            user: session(server.connect(user)).into(),
            private: session(server.connect(private)).into(),
        };
        test(&fixture);
        drop(fixture);
        server.request_stop();
        thread.join();
    });
}

fn context() -> CpuContext {
    let mut context = CpuContext::default();
    let registers = context.aarch64_mut();
    registers.set(aarch64::Register::X0, 0x1234);
    registers.set(aarch64::Register::Pc, 0x80_0000);
    registers.stack_trace[..3].copy_from_slice(&[1, 2, 3]);
    registers.stack_trace_size = 3;
    context
}

#[test]
fn tells_others_about_the_first_error() {
    with_clients(config(), |fixture| {
        let event = fixture.private.fatal_event().unwrap().unwrap();
        let event = KernelEvent::from_handles(Some(event), None, ClearMode::Auto);
        let mut seen = CpuContext::default();
        let nothing = (Ok(()), ProgramId::INVALID, Policy::default());
        assert_eq!(fixture.private.fatal_context(&mut seen), Ok(nothing));
        assert!(!event.try_wait());

        let policy = Policy::ERROR_SCREEN;
        let throw = |error| {
            let user = &fixture.user;
            user.throw_fatal_with_cpu_context(error, SendProcessId, policy, &context())
        };
        assert_eq!(throw(Err(error())), Ok(()));
        assert!(event.try_wait());
        let reported = (Err(error()), OWN_PROGRAM, policy);
        assert_eq!(fixture.private.fatal_context(&mut seen), Ok(reported));
        assert_eq!(seen.aarch64().registers, context().aarch64().registers);
        // Traces always have the full size.
        assert_eq!(seen.aarch64().stack_trace().len(), 32);
        assert_eq!(seen.aarch64().stack_trace()[..4], [1, 2, 3, 0]);

        let crash = fixture.lab.incident().crash;
        assert_eq!((crash.error, crash.policy), (error(), policy));
        assert_eq!(
            (crash.program_id, crash.reporter),
            (OWN_PROGRAM, OWN_PROGRAM)
        );
        assert!(!crash.is_creport);
        // The kernel does not let a process debug itself.
        assert_eq!((crash.process_name(), crash.tls_address), (&b""[..], 0));

        assert_eq!(
            throw(Err(err::SYSTEM_PROGRAM_ABORT)),
            Err(fatal::ALREADY_THROWN)
        );
        assert_eq!(fixture.private.fatal_context(&mut seen), Ok(reported));
        assert!(!event.try_wait());
    });
}

#[test]
fn the_short_commands_have_defaults() {
    with_clients(config(), |fixture| {
        assert_eq!(
            fixture.user.throw_fatal(Err(error()), SendProcessId),
            Ok(())
        );
        let crash = fixture.lab.incident().crash;
        assert_eq!(crash.policy, Policy::ERROR_REPORT_AND_ERROR_SCREEN);
        assert_eq!(crash.cpu_context.aarch64().register_set_flags, 0);
    });
    with_clients(config(), |fixture| {
        let (user, policy) = (&fixture.user, Policy::ERROR_SCREEN);
        assert_eq!(
            user.throw_fatal_with_policy(Ok(()), SendProcessId, policy),
            Ok(())
        );
        let crash = fixture.lab.incident().crash;
        assert_eq!(
            (crash.error, crash.policy),
            (err::SYSTEM_PROGRAM_ABORT, policy)
        );
    });
    with_clients(config(), |fixture| {
        let (program, trace) = (ProgramId(0x99), HashedTraceContext::default());
        let user = &fixture.user;
        let result =
            user.throw_fatal_with_hashed_trace_context(Err(error()), SendProcessId, program, trace);
        assert_eq!(result, Ok(()));
        let crash = fixture.lab.incident().crash;
        assert_eq!((crash.program_id, crash.reporter), (program, program));
        assert_eq!(crash.policy, Policy::ERROR_SCREEN);
    });
}

#[test]
fn an_error_for_a_report_does_not_stop_the_console() {
    with_clients(config(), |fixture| {
        let throw = |policy| {
            let user = &fixture.user;
            user.throw_fatal_with_policy(Err(error()), SendProcessId, policy)
        };
        assert_eq!(throw(Policy::ERROR_REPORT), Ok(()));
        assert!(fixture.lab.incidents.lock().unwrap().is_empty());
        assert_eq!(throw(Policy::ERROR_SCREEN), Ok(()));
        assert_eq!(throw(Policy::ERROR_REPORT), Ok(()));
        assert_eq!(throw(Policy::ERROR_SCREEN), Err(fatal::ALREADY_THROWN));
    });
}

#[test]
fn settings_can_turn_the_screen_off() {
    let mut config = config();
    config.shows_crashes = false;
    with_clients(config, |fixture| {
        assert_eq!(
            fixture.user.throw_fatal(Err(error()), SendProcessId),
            Ok(())
        );
        assert!(fixture.lab.incidents.lock().unwrap().is_empty());
        let again = fixture.user.throw_fatal(Err(error()), SendProcessId);
        assert_eq!(again, Err(fatal::ALREADY_THROWN));
    });
}

#[test]
fn there_are_three_events() {
    with_clients(config(), |fixture| {
        for _ in 0..3 {
            assert!(fixture.private.fatal_event().unwrap().is_some());
        }
        let event = fixture.private.fatal_event();
        assert_eq!(event.err(), Some(fatal::TOO_MANY_EVENTS));
    });
}

#[test]
fn creport_names_the_program_that_crashed() {
    with_clients(config(), |fixture| {
        let creport = SystemProgramId::CREPORT.into();
        let mut programs = fixture.lab.programs.lock().unwrap();
        programs.insert(simulation::PROCESS_ID, creport);
        drop(programs);

        let mut context = context();
        context.aarch64_mut().set_program_id(CRASHED_PROGRAM);
        let (error, policy) = (Err(error()), Policy::ERROR_SCREEN);
        let user = &fixture.user;
        let result = user.throw_fatal_with_cpu_context(error, SendProcessId, policy, &context);
        assert_eq!(result, Ok(()));
        let crash = fixture.lab.incident().crash;
        assert!(crash.is_creport);
        assert_eq!(
            (crash.program_id, crash.reporter),
            (CRASHED_PROGRAM, creport)
        );
        let mut seen = CpuContext::default();
        let reported = (error, creport, policy);
        assert_eq!(fixture.private.fatal_context(&mut seen), Ok(reported));
    });
}

#[test]
fn unknown_policies_end_the_program() {
    run(TargetFirmware::CURRENT, || {
        let service = service(config());
        let throw = || {
            let client = ClientProcessId(simulation::PROCESS_ID);
            service.throw_fatal_with_policy(Err(error()), client, Policy(3))
        };
        assert!(catch_unwind(AssertUnwindSafe(throw)).is_err());
        assert!(service.system().incidents.lock().unwrap().is_empty());
    });
}

#[test]
fn reports_errors_of_its_own() {
    run(TargetFirmware::CURRENT, || {
        let service = service(config());
        let error = Err(fatal::IN_REPAIR_WITHOUT_VOL_HELD);
        assert_eq!(service.throw_own(error), Ok(()));
        let crash = service.system().incident().crash;
        assert_eq!(crash.error, fatal::IN_REPAIR_WITHOUT_VOL_HELD);
        assert_eq!(
            (crash.policy, crash.program_id),
            (Policy::ERROR_SCREEN, OWN_PROGRAM)
        );
    });
}
