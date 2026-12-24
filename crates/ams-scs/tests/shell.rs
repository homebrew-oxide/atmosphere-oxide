// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs the servers with a computer that exists only in memory.

#[path = "../../ams-host-socket/tests/common/mod.rs"]
mod host;

use std::collections::VecDeque;
use std::fmt::Write;
use std::sync::{Arc, Mutex};

use ams_host_socket::HostConnection;
use ams_ldr::IShellInterface as ILoaderShell;
use ams_ncm_types::{ProgramId, ProgramLocation, StorageId};
use ams_os::thread::{self, JoinHandle, ThreadOptions, ThreadStorage};
use ams_os::{ClearMode, KernelEvent};
use ams_pgl::cmif::{IEventObserver, IShellInterface};
use ams_pgl::{EventObserver, LaunchFlags, ProgramLaunchProperty, SnapShotDumpType};
use ams_pm::{ProcessEvent, ProcessEventInfo};
use ams_results::{Result, cs, ldr, pgl};
use ams_scs::*;
use ams_sf::Session;
use ams_sf::{InBuffer, InPointerBuffer, Object, OutCopyHandle, OutMoveHandle, ServerManager};
use ams_svc_user::simulation;
use ams_util::TimeSpan;
use bytemuck::bytes_of;

use host::{Computer, ComputerSocket};

const PORT: &str = "iywys@$cs";

/// Events, subscriptions and commands with everything that upstream sent for them.
const EVENTS: &str = include_str!("events.txt");

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn settle() {
    thread::sleep(TimeSpan::from_millis(1));
}

fn spawn(name: &str, main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage = leak(ThreadStorage::<0x10000>::new());
    storage.spawn(&ThreadOptions::new(name, 16), main).unwrap()
}

/// A connection that keeps what was sent.
#[derive(Default)]
struct Recorder(Mutex<Vec<u8>>);

impl HostConnection for Recorder {
    fn send(&self, data: &[u8]) -> Option<usize> {
        self.0.lock().unwrap().extend(data);
        Some(data.len())
    }

    fn receive(&self, _: &mut [u8]) -> Option<usize> {
        None
    }

    fn shut_down(&self) {}
}

#[test]
fn sends_the_same_as_upstream() {
    simulation::run(|| {
        let shell = Shell::new();
        let recorders: [_; 4] = std::array::from_fn(|_| Arc::new(Recorder::default()));
        let connections = recorders
            .clone()
            .map(|recorder| -> Arc<dyn HostConnection> { recorder });
        for (number, line) in EVENTS.lines().enumerate() {
            let (question, _) = line.split_once(" =").unwrap();
            let words: Vec<_> = question.split(' ').collect();
            let numbers: Vec<u64> = words[1..]
                .iter()
                .map(|word| word.parse().unwrap())
                .collect();
            let mut answer = format!("{question} =");
            match (words[0], &numbers[..]) {
                ("subscribe", &[socket, id]) => {
                    let result = shell.subscribe(&connections[socket as usize], id);
                    write!(
                        answer,
                        " {:x}",
                        result.map_or_else(|error| error.raw(), |()| 0)
                    )
                    .unwrap();
                }
                ("unsubscribe", &[socket]) => shell.unsubscribe(&connections[socket as usize]),
                ("command", &[socket, id, command]) => {
                    let header = CommandHeader {
                        id,
                        command: Command(command as u32),
                        body_size: 0,
                    };
                    let connection = &connections[socket as usize];
                    assert!(Unsupported.process_command(&shell, &header, &[], connection));
                }
                ("event", &[event, process_id]) => {
                    let info = ProcessEventInfo::new(ProcessEvent(event as u32), process_id);
                    shell.handle_event(&info);
                }
                _ => panic!("{line}"),
            }
            // Upstream sends in the order of the subscriptions, so sort both by the connection.
            for (socket, recorder) in recorders.iter().enumerate() {
                let data = std::mem::take(&mut *recorder.0.lock().unwrap());
                if !data.is_empty() {
                    write!(answer, " {socket}:").unwrap();
                    data.iter()
                        .for_each(|byte| write!(answer, "{byte:02x}").unwrap());
                }
            }
            let (_, expected) = line.split_once('=').unwrap();
            let mut expected: Vec<_> = expected.split_whitespace().collect();
            expected.sort_unstable();
            let expected = [vec![question, "="], expected].concat().join(" ");
            assert_eq!(answer, expected, "line {}", number + 1);
        }
    });
}

/// Keeps the commands. The command [`Command::REBOOT`] ends the connection.
#[derive(Default)]
struct Processor(Mutex<Vec<(u64, usize)>>);

impl CommandProcessor for Processor {
    fn process_command(
        &self,
        shell: &Shell,
        header: &CommandHeader,
        body: &[u8],
        connection: &Arc<dyn HostConnection>,
    ) -> bool {
        assert!(body.iter().all(|&byte| byte == header.id as u8));
        self.0.lock().unwrap().push((header.id, body.len()));
        match header.command {
            Command::REBOOT => return false,
            Command::SUBSCRIBE_PROCESS_EVENT => shell.subscribe(connection, header.id).unwrap(),
            _ => {}
        }
        shell.send_success(&**connection, header.id);
        true
    }
}

struct Test {
    shell: &'static Shell,
    processor: &'static Processor,
    server: &'static ShellServer,
    computer: Computer,
    thread: JoinHandle,
}

impl Test {
    fn start() -> Self {
        let shell = leak(Shell::new());
        let processor = leak(Processor::default());
        let server = leak(ShellServer::new(PORT));
        let computer = Computer::default();
        let sockets = computer.clone();
        let thread = spawn("server", move || server.run(&sockets, shell, processor));
        Self {
            shell,
            processor,
            server,
            computer,
            thread,
        }
    }

    fn stop(self) {
        self.server.stop();
        self.thread.join();
    }
}

fn send_command(socket: &ComputerSocket, command: Command, id: u64, size: usize) {
    let header = CommandHeader {
        id,
        command,
        body_size: size as u32,
    };
    socket.send(bytes_of(&header));
    socket.send(&vec![id as u8; size]);
}

fn receive(socket: &ComputerSocket, size: usize) -> (ResponseHeader, Vec<u8>) {
    let mut data = socket.receive(0x10 + size);
    let body = data.split_off(0x10);
    (bytemuck::pod_read_unaligned(&data), body)
}

fn success(id: u64) -> (ResponseHeader, Vec<u8>) {
    let header = ResponseHeader {
        id,
        response: Response::SUCCESS,
        body_size: 0,
    };
    (header, Vec::new())
}

#[test]
fn handles_commands_of_connections() {
    simulation::run(|| {
        let test = Test::start();
        let socket = test.computer.connect(PORT);
        for (id, size) in [(1, 0), (2, 5), (3, 0xFFFF)] {
            send_command(&socket, Command::GET_TITLE_NAME, id, size);
            assert_eq!(receive(&socket, 0), success(id));
        }
        // The body has to be smaller than the buffer.
        send_command(&socket, Command::GET_TITLE_NAME, 4, 0x10000);
        settle();
        assert!(socket.is_closed());

        // A processor can end the connection, and the computer can do it in a command.
        let socket = test.computer.connect(PORT);
        send_command(&socket, Command::REBOOT, 5, 1);
        settle();
        assert!(socket.is_closed());
        let socket = test.computer.connect(PORT);
        socket.send(&[1; 0x18]);
        socket.close();
        let socket = test.computer.connect(PORT);
        send_command(&socket, Command::SHUTDOWN, 6, 2);
        assert_eq!(receive(&socket, 0), success(6));

        let commands = [(1, 0), (2, 5), (3, 0xFFFF), (5, 1), (6, 2)];
        assert_eq!(*test.processor.0.lock().unwrap(), commands);
        // This ends the connection that is still open.
        test.stop();
        assert!(socket.is_closed());
    });
}

#[test]
fn waits_for_the_computer() {
    simulation::run(|| {
        let computer = Computer::default();
        computer.fail(3);
        let server = leak(ShellServer::new(PORT));
        let sockets = computer.clone();
        let thread = spawn("server", move || {
            server.run(&sockets, &Shell::new(), &Unsupported);
        });
        let socket = computer.connect(PORT);
        send_command(&socket, Command::REBOOT, 7, 0);
        let (header, body) = receive(&socket, 4);
        assert_eq!((header.id, header.response), (7, Response::ERROR));
        assert_eq!(body, cs::UNKNOWN_COMMAND.raw().to_le_bytes());
        socket.close();
        settle();

        computer.close_port(PORT);
        let socket = computer.connect(PORT);
        send_command(&socket, Command::REBOOT, 8, 0);
        assert_eq!(receive(&socket, 4).0.id, 8);
        server.stop();
        thread.join();
    });
}

#[test]
fn stops_without_a_computer() {
    simulation::run(|| {
        let test = Test::start();
        test.computer.fail(1000);
        settle();
        test.stop();

        let test = Test::start();
        settle();
        test.stop();
    });
}

/// Pretends to be `pgl` and `ldr:shel`.
struct Launcher {
    /// The service fails when this is `None`.
    events: Mutex<Option<VecDeque<ProcessEventInfo>>>,
    event: KernelEvent,
    /// What the server calls would do.
    calls: Mutex<Vec<String>>,
    has_too_many_arguments: Mutex<bool>,
}

impl Launcher {
    fn log(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

struct Observer(&'static Launcher);

impl IEventObserver for Observer {
    fn get_shell_event(&self) -> Result<OutCopyHandle> {
        let handle = self.0.event.readable();
        Ok(handle.map_or(OutCopyHandle::NONE, OutCopyHandle::Kept))
    }

    fn get_shell_event_info(&self) -> Result<ProcessEventInfo> {
        let mut events = self.0.events.lock().unwrap();
        let events = events.as_mut().ok_or(ldr::ARGUMENT_COUNT_OVERFLOW)?;
        events.pop_front().ok_or(pgl::NOT_AVAILABLE)
    }
}

impl IShellInterface for Launcher {
    fn launch_program(
        &self,
        location: ProgramLocation,
        pm_flags: u32,
        pgl_flags: LaunchFlags,
    ) -> Result<u64> {
        let id = location.program_id.0;
        self.log(format!("launch {id:x} {pm_flags:x} {:x}", pgl_flags.bits()));
        match id {
            0xBAD => Err(pgl::NOT_AVAILABLE),
            _ => Ok(0x51),
        }
    }

    fn create_shell_event(&self) -> Result<Object<dyn IEventObserver>> {
        Err(pgl::NOT_AVAILABLE)
    }

    fn terminate_process(&self, _: u64) -> Result {
        unimplemented!()
    }

    fn launch_program_from_host(&self, _: InBuffer<'_>, _: u32) -> Result<u64> {
        unimplemented!()
    }

    fn get_program_launch_property_from_host(
        &self,
        _: InBuffer<'_>,
    ) -> Result<ProgramLaunchProperty> {
        unimplemented!()
    }

    fn get_running_application_process_id(&self) -> Result<u64> {
        unimplemented!()
    }

    fn boost_system_memory_resource_limit(&self, _: u64) -> Result {
        unimplemented!()
    }

    fn is_running_process(&self, _: u64) -> Result<bool> {
        unimplemented!()
    }

    fn enable_application_crash_report(&self, _: bool) -> Result {
        unimplemented!()
    }

    fn is_application_crash_report_enabled(&self) -> Result<bool> {
        unimplemented!()
    }

    fn enable_application_all_thread_dump_on_crash(&self, _: bool) -> Result {
        unimplemented!()
    }

    fn trigger_snap_shot_dumper(&self, _: SnapShotDumpType, _: InBuffer<'_>) -> Result {
        unimplemented!()
    }

    fn command_21(&self, _: u32, _: InBuffer<'_>, _: InBuffer<'_>) -> Result<u64> {
        unimplemented!()
    }
}

impl ILoaderShell for Launcher {
    fn set_program_argument(&self, id: ProgramId, arguments: InPointerBuffer<'_>) -> Result {
        if *self.has_too_many_arguments.lock().unwrap() {
            self.log(format!("full {:x}", id.0));
            return Err(ldr::ARGUMENT_COUNT_OVERFLOW);
        }
        self.log(format!("arguments {:x} {:?}", id.0, arguments.as_slice()));
        Ok(())
    }

    fn set_program_argument_deprecated(
        &self,
        id: ProgramId,
        arguments: InPointerBuffer<'_>,
        _: u32,
    ) -> Result {
        self.set_program_argument(id, arguments)
    }

    fn flush_arguments(&self) -> Result {
        *self.has_too_many_arguments.lock().unwrap() = false;
        self.log("flush".to_owned());
        Ok(())
    }

    fn register_external_code(&self, _: ProgramId) -> Result<OutMoveHandle> {
        unimplemented!()
    }

    fn unregister_external_code(&self, _: ProgramId) {
        unimplemented!()
    }
}

/// Calls `f` with a server and an object for both services.
fn with_launcher(
    f: impl FnOnce(&'static ServerManager<1, 4, 0x400, 0, 0>, &'static Launcher) + Send + 'static,
) {
    simulation::run(|| {
        let launcher = leak(Launcher {
            events: Mutex::new(Some(VecDeque::new())),
            event: KernelEvent::create(ClearMode::Auto).unwrap(),
            calls: Mutex::default(),
            has_too_many_arguments: Mutex::new(false),
        });
        let server = leak(ServerManager::new());
        let thread = spawn("launcher", || server.run());
        f(server, launcher);
        server.request_stop();
        thread.join();
    });
}

#[test]
fn starts_programs_with_arguments() {
    with_launcher(|server, launcher| {
        let connect = |handle: Result<_>| Session::new(handle.unwrap()).unwrap();
        let object: Object<dyn ILoaderShell> = Object::from_static(launcher);
        let loader = ams_ldr::Shell::from_session(connect(server.connect(object)));
        let object: Object<dyn IShellInterface> = Object::from_static(launcher);
        let shell = ams_pgl::Shell::Cmif(connect(server.connect(object)).into());

        let launch = |id, flags| {
            let location = ProgramLocation::new(ProgramId(id), StorageId::BUILT_IN_SYSTEM);
            launch_program(&loader, &shell, location, b"ab", flags)
        };
        assert_eq!(launch(0x100, ams_pm::LaunchFlags::empty()).unwrap(), 0x51);
        *launcher.has_too_many_arguments.lock().unwrap() = true;
        let error = launch(0xBAD, ams_pm::LaunchFlags::START_SUSPENDED).unwrap_err();
        assert_eq!(error.code(), pgl::NOT_AVAILABLE);

        let calls = [
            "arguments 100 [97, 98]",
            "launch 100 1 0",
            "arguments 100 [0]",
            "full bad",
            "flush",
            "arguments bad [97, 98]",
            "launch bad 11 0",
            "arguments bad [0]",
        ];
        assert_eq!(*launcher.calls.lock().unwrap(), calls);
    });
}

#[test]
fn tells_the_computer_about_processes() {
    with_launcher(|server, launcher| {
        let test = Test::start();
        let socket = test.computer.connect(PORT);
        send_command(&socket, Command::SUBSCRIBE_PROCESS_EVENT, 9, 0);
        assert_eq!(receive(&socket, 0), success(9));

        let observer: Object<dyn IEventObserver> = {
            static OBSERVERS: ams_sf::ObjectPool<Observer, 1> = ams_sf::ObjectPool::new();
            OBSERVERS.insert(Observer(launcher)).unwrap()
        };
        let session = Session::new(server.connect(observer).unwrap()).unwrap();
        let observer = EventObserver::Cmif(session.into());
        let shell = test.shell;
        let thread = spawn("events", move || {
            let error = shell.follow_processes(&observer).unwrap_err();
            assert_eq!(error.code(), ldr::ARGUMENT_COUNT_OVERFLOW);
        });
        let events = [
            (ProcessEvent::EXCEPTION, 0x51),
            (ProcessEvent::STARTED, 0x52),
            (ProcessEvent::DEBUG_BREAK, 0x52),
            (ProcessEvent::EXCEPTION, 0x52),
            (ProcessEvent::EXITED, 0x52),
            (ProcessEvent::EXITED, 0x52),
        ];
        for (event, process_id) in events {
            let info = ProcessEventInfo::new(event, process_id);
            launcher
                .events
                .lock()
                .unwrap()
                .as_mut()
                .unwrap()
                .push_back(info);
        }
        launcher.event.signal();

        for (response, size) in [
            (Response::PROGRAM_LAUNCHED, 8),
            (Response::JIT_DEBUG, 0),
            (Response::PROGRAM_EXITED, 8),
        ] {
            let (header, body) = receive(&socket, size);
            assert_eq!((header.id, header.response), (9, response));
            assert_eq!(header.body_size as usize, size);
            assert_eq!(body, 0x52u64.to_le_bytes()[..size]);
        }

        // Another connection can subscribe after this one has gone.
        socket.close();
        settle();
        let socket = test.computer.connect(PORT);
        send_command(&socket, Command::SUBSCRIBE_PROCESS_EVENT, 10, 0);
        assert_eq!(receive(&socket, 0), success(10));
        test.stop();

        *launcher.events.lock().unwrap() = None;
        launcher.event.signal();
        thread.join();
    });
}
