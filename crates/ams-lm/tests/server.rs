// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs the server with an SD card and a computer that exist only in memory.

#[path = "../../ams-host-socket/tests/common/mod.rs"]
mod host;

use std::sync::{Arc, Mutex};

use ams_diag::Severity;
use ams_fs::{EventNotifier, FileSystem};
use ams_fs_mock::MockFileSystem;
use ams_lm::*;
use ams_os::thread::{self, JoinHandle, ThreadOptions, ThreadStorage};
use ams_os::{ClearMode, KernelEvent, SystemEvent};
use ams_psc::PmState;
use ams_results::{Result, fs, time};
use ams_sf::{SendProcessId, Session};
use ams_svc_user::simulation;
use ams_time::PosixTime;
use ams_util::TimeSpan;

use host::Computer;

const PORT: &str = "iywys@$LogManager";

/// 2023-11-14 22:13:20
const START: i64 = 1_700_000_000;

/// An SD card slot and a clock.
#[derive(Default)]
struct Console {
    sd_card: Mutex<Option<MockFileSystem>>,
    events: Mutex<Vec<KernelEvent>>,
    /// The time at the start of the simulation, if the user has set it.
    start: Mutex<Option<i64>>,
}

impl Console {
    fn insert(&self, sd_card: Option<&MockFileSystem>) {
        *self.sd_card.lock().unwrap() = sd_card.cloned();
        for event in &*self.events.lock().unwrap() {
            event.signal();
        }
        settle();
    }

    fn set_time(&self, start: Option<i64>) {
        *self.start.lock().unwrap() = start;
    }
}

struct Notifier(Arc<Console>);

impl EventNotifier for Notifier {
    fn bind_event(&self, clear_mode: ClearMode) -> Result<SystemEvent> {
        let mut event = KernelEvent::create(clear_mode)?;
        let readable = event.take_readable();
        self.0.events.lock().unwrap().push(event);
        Ok(KernelEvent::from_handles(readable, None, clear_mode).into())
    }
}

/// The part of the console that the server has.
struct ConsoleRef(Arc<Console>);

impl Platform for ConsoleRef {
    fn user_time(&self) -> Result<PosixTime> {
        match *self.0.start.lock().unwrap() {
            Some(start) => Ok(PosixTime(start + simulation::now().as_secs())),
            None => Err(time::NOT_INITIALIZED),
        }
    }

    fn sd_card_notifier(&self) -> Result<Box<dyn EventNotifier>> {
        Ok(Box::new(Notifier(self.0.clone())))
    }

    fn is_sd_card_inserted(&self) -> bool {
        self.0.sd_card.lock().unwrap().is_some()
    }

    fn open_sd_card(&self) -> Result<Box<dyn FileSystem>> {
        match &*self.0.sd_card.lock().unwrap() {
            Some(sd_card) => Ok(Box::new(sd_card.clone())),
            None => Err(fs::SD_CARD_NOT_PRESENT),
        }
    }
}

/// Lets all other threads work until they wait.
fn settle() {
    thread::sleep(TimeSpan::from_millis(1));
}

fn spawn(name: &str, main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage: &'static _ = Box::leak(Box::new(ThreadStorage::<0x10000>::new()));
    storage.spawn(&ThreadOptions::new(name, 16), main).unwrap()
}

struct Test {
    logs: &'static LogManager,
    server: &'static Server,
    console: Arc<Console>,
    computer: Computer,
    threads: Vec<JoinHandle>,
}

impl Test {
    fn start(is_sd_card_enabled: bool) -> Self {
        let console = Arc::new(Console::default());
        console.set_time(Some(START));
        let computer = Computer::default();
        let logs: &'static LogManager = Box::leak(Box::new(LogManager::new()));
        let server: &'static Server = Box::leak(Box::new(Server::new()));

        let config = Config {
            is_sd_card_enabled,
            sd_card_directory: b"atmosphere/binlogs".to_vec(),
            serial_number: "XAW1".to_owned(),
            is_host_enabled: true,
        };
        let platform = ConsoleRef(console.clone());
        let sockets = computer.clone();
        let threads = vec![
            spawn("server", || server.run()),
            spawn("flush", move || logs.flush_logs(&config, &platform)),
            spawn("host", move || logs.serve_host(&sockets)),
        ];
        settle();
        Self {
            logs,
            server,
            console,
            computer,
            threads,
        }
    }

    fn service(&self) -> Session {
        Session::new(self.server.connect(self.logs.log_service()).unwrap()).unwrap()
    }

    fn logger(&self) -> LoggerClient<Session> {
        let service = LogServiceClient::from(self.service());
        service.open_logger(SendProcessId).unwrap().unwrap()
    }

    fn getter(&self) -> LogGetterClient<Session> {
        let getter = self.server.connect(self.logs.log_getter()).unwrap();
        Session::new(getter).unwrap().into()
    }

    fn stop(self) {
        self.logs.stop();
        self.server.request_stop();
        for thread in self.threads {
            thread.join();
        }
    }
}

/// Returns the packets of a line with a clock and text.
fn line(text: &str) -> Vec<Vec<u8>> {
    let mut packets = Vec::new();
    let mut buffer = [0; 0x100];
    let mut packet = PacketWriter::new(&mut buffer, Severity::Warn, 1, |packet| {
        packets.push(packet.to_vec());
        true
    });
    packet.push(
        ChunkKey::USER_SYSTEM_CLOCK,
        &simulation::now().as_secs().to_le_bytes(),
    );
    packet.push_text(ChunkKey::TEXT_LOG, text);
    drop(packet);
    packets
}

fn log(logger: &LoggerClient<Session>, text: &str) {
    for packet in line(text) {
        logger.log(&packet).unwrap();
    }
}

type Chunks = Vec<(ChunkKey, Vec<u8>)>;

/// Returns the chunks of each packet, and checks the process.
fn chunks(data: &[u8]) -> Vec<Chunks> {
    let mut size = 0;
    let packets = Packets::new(data)
        .map(|packet| {
            size += PacketHeader::SIZE + packet.payload.len();
            let keys = packet.chunks().map(|chunk| chunk.key);
            let is_from_server = keys.eq([ChunkKey::LOG_PACKET_DROP_COUNT]);
            let process_id = if is_from_server {
                0
            } else {
                simulation::PROCESS_ID
            };
            assert_eq!(packet.header.process_id, process_id);
            packet
                .chunks()
                .map(|chunk| (chunk.key, chunk.data.to_vec()))
                .collect()
        })
        .collect();
    assert_eq!(size, data.len(), "there is a damaged packet");
    packets
}

/// Returns the packets of a file on the SD card.
fn file(sd_card: &MockFileSystem, name: &str) -> Vec<Chunks> {
    let path = format!("/atmosphere/binlogs/XAW1_{name}.nxbinlog");
    let data = sd_card.get(&path).unwrap_or_else(|| panic!("no {path}"));
    let (header, packets) = data.split_at(8);
    assert_eq!(header, b"hphp\x01\0\0\0");
    chunks(packets)
}

fn begin() -> Chunks {
    vec![(ChunkKey::LOG_SESSION_BEGIN, vec![1])]
}

fn end() -> Chunks {
    vec![(ChunkKey::LOG_SESSION_END, vec![1])]
}

fn text(time: i64, text: &str) -> Chunks {
    vec![
        (ChunkKey::USER_SYSTEM_CLOCK, time.to_le_bytes().to_vec()),
        (ChunkKey::TEXT_LOG, text.as_bytes().to_vec()),
    ]
}

fn dropped(count: u64) -> Chunks {
    vec![(
        ChunkKey::LOG_PACKET_DROP_COUNT,
        count.to_le_bytes().to_vec(),
    )]
}

#[test]
fn sends_the_log_of_a_program() {
    simulation::run(|| {
        let test = Test::start(true);
        let sd_card = MockFileSystem::new();
        test.console.insert(Some(&sd_card));

        ams_lm::set_destination(LogDestination::ALL);
        initialize_with_session(test.service()).unwrap();
        ams_diag::set_process_name("test");
        thread::sleep(TimeSpan::from_secs(3));
        ams_diag::log!(module: "module", severity: Error, verbosity: 2, "one: {}", "é".repeat(200));
        let line_number = line!() - 1;
        ams_diag::log!("two");
        settle();
        finalize();
        settle();

        let packets = file(&sd_card, "20231114221320");
        let [first, lines @ .., last] = &packets[..] else {
            panic!("no packets");
        };
        assert_eq!((first, last), (&begin(), &end()));
        let message = format!("one: {}", "é".repeat(200));
        let message = &message[..message.floor_char_boundary(0xFF)];
        let expected = |line: u32, module: &str, message: &str| {
            vec![
                (
                    ChunkKey::USER_SYSTEM_CLOCK,
                    (START + 3).to_le_bytes().to_vec(),
                ),
                (ChunkKey::LINE_NUMBER, line.to_le_bytes().to_vec()),
                (ChunkKey::FILE_NAME, file!().into()),
                (ChunkKey::FUNCTION_NAME, module_path!().into()),
                (ChunkKey::MODULE_NAME, module.into()),
                (
                    ChunkKey::THREAD_NAME,
                    thread::current().name().as_bytes().to_vec(),
                ),
                (ChunkKey::PROCESS_NAME, b"test".to_vec()),
                (ChunkKey::TEXT_LOG, format!("{message}\n").into()),
            ]
        };
        assert_eq!(
            lines,
            [
                expected(line_number, "module", message),
                expected(line_number + 2, "", "two"),
            ]
        );
        test.stop();
    });
}

#[test]
fn starts_a_file_for_each_card() {
    simulation::run(|| {
        let test = Test::start(true);
        let logger = test.logger();
        log(&logger, "one");
        settle();

        // The first logs wait for a card.
        let first = MockFileSystem::new();
        test.console.insert(Some(&first));
        log(&logger, "two");
        settle();
        let name = "20231114221320";
        let mut expected = vec![begin(), text(START, "one"), text(START, "two")];
        assert_eq!(file(&first, name), expected);

        // A card with an error gets no more logs, but another one does.
        first.set_failure(Some(fs::SD_CARD_ACCESS_FAILED.into()));
        log(&logger, "three");
        settle();
        first.set_failure(None);
        log(&logger, "four");
        settle();
        assert_eq!(file(&first, name), expected);
        test.console.insert(None);
        test.console.insert(Some(&first));
        settle();
        expected = vec![text(START, "three")];
        expected.push(text(START, "four"));
        assert_eq!(file(&first, "20231114221320_2"), expected);

        let second = MockFileSystem::new();
        first.set_failure(Some(fs::SD_CARD_ACCESS_FAILED.into()));
        log(&logger, "five");
        thread::sleep(TimeSpan::from_secs(60));
        test.console.insert(Some(&second));
        assert_eq!(file(&second, "20231114221420"), [text(START, "five")]);
        drop(logger);
        settle();
        assert_eq!(
            file(&second, "20231114221420"),
            [text(START, "five"), end()]
        );
        test.stop();
    });
}

#[test]
fn waits_for_the_time() {
    simulation::run(|| {
        let test = Test::start(true);
        test.console.set_time(Some(-100));
        let sd_card = MockFileSystem::new();
        test.console.insert(Some(&sd_card));
        let logger = test.logger();
        settle();
        test.console.set_time(Some(START));
        thread::sleep(TimeSpan::from_secs(1));
        log(&logger, "one");
        settle();
        assert_eq!(
            file(&sd_card, "20231114221321"),
            [begin(), text(START + 1, "one")]
        );

        // It only waits 15 seconds, and only once.
        test.console.set_time(Some(-1000));
        log(&logger, "two");
        thread::sleep(TimeSpan::from_secs(14));
        assert_eq!(file(&sd_card, "20231114221321").len(), 2);
        thread::sleep(TimeSpan::from_secs(1));
        assert_eq!(file(&sd_card, "20231114221321")[2], text(-15, "two"));
        log(&logger, "three");
        settle();
        assert_eq!(file(&sd_card, "20231114221321")[3], text(0, "three"));
        drop(logger);
        test.stop();
    });
}

#[test]
fn sends_logs_to_a_computer() {
    simulation::run(|| {
        let test = Test::start(false);
        // The settings do not allow the SD card.
        let sd_card = MockFileSystem::new();
        test.console.insert(Some(&sd_card));
        let logger = test.logger();

        let long = "0123456789".repeat(15);
        for _ in 0..20 {
            log(&logger, &long);
        }
        let expected = [vec![begin()], vec![text(START, &long); 20]].concat();
        let size = |packets: &[Chunks]| -> usize {
            let chunk = |(_, data): &(_, Vec<u8>)| 2 + usize::from(data.len() > 127) + data.len();
            let packet = |chunks: &Chunks| 0x18 + chunks.iter().map(chunk).sum::<usize>();
            packets.iter().map(packet).sum()
        };
        let socket = test.computer.connect(PORT);
        socket.send(b"this means nothing");
        assert_eq!(chunks(&socket.receive(size(&expected))), expected);

        // The next connection gets what the first one missed.
        socket.close();
        settle();
        log(&logger, "one");
        settle();
        let socket = test.computer.connect(PORT);
        let expected = [text(START, "one")];
        assert_eq!(chunks(&socket.receive(size(&expected))), expected);

        logger.set_destination(LogDestination::empty()).unwrap();
        log(&logger, "two");
        logger
            .set_destination(LogDestination::TARGET_MANAGER)
            .unwrap();
        log(&logger, "three");
        let expected = [text(START, "three")];
        assert_eq!(chunks(&socket.receive(size(&expected))), expected);
        assert!(sd_card.get("/atmosphere/binlogs").is_none());
        drop(logger);
        test.stop();
        assert!(socket.is_closed());
    });
}

#[test]
fn opens_the_port_again() {
    simulation::run(|| {
        let test = Test::start(false);
        let logger = test.logger();
        let socket = test.computer.connect(PORT);
        settle();
        test.computer.fail(3);
        // The module cannot open the port for three seconds after this.
        test.computer.close_port(PORT);
        socket.close();
        settle();
        log(&logger, "one");
        let socket = test.computer.connect(PORT);
        assert!((3..=4).contains(&simulation::now().as_secs()));
        let packets = chunks(&socket.receive(line("one")[0].len()));
        assert_eq!(packets, [text(START, "one")]);
        drop(logger);
        test.stop();
    });
}

#[test]
fn tells_how_many_packets_are_lost() {
    simulation::run(|| {
        let test = Test::start(true);
        let logger = test.logger();
        // One buffer waits for a destination, and the other one gets full.
        settle();
        let long = "0123456789".repeat(15);
        let packet_size = line(&long)[0].len();
        let fitting = 128 * 1024 / packet_size;
        for _ in 0..fitting + 5 {
            log(&logger, &long);
        }

        let sd_card = MockFileSystem::new();
        test.console.insert(Some(&sd_card));
        let packets = file(&sd_card, "20231114221320");
        let expected = [
            vec![begin()],
            vec![text(START, &long); fitting],
            vec![dropped(5)],
        ]
        .concat();
        assert!(packets == expected, "{} packets", packets.len());

        // With a destination, programs wait until there is room.
        for _ in 0..2 * fitting + 5 {
            log(&logger, &long);
        }
        settle();
        let packets = file(&sd_card, "20231114221320");
        assert_eq!(packets.len(), expected.len() + 2 * fitting + 5);
        assert!(
            packets[expected.len()..]
                .iter()
                .all(|chunks| *chunks == text(START, &long))
        );
        drop(logger);
        test.stop();
    });
}

#[test]
fn does_not_wait_while_the_console_sleeps() {
    simulation::run(|| {
        let test = Test::start(false);
        let logger = test.logger();
        let socket = test.computer.connect(PORT);
        settle();
        let long = "0123456789".repeat(15);
        let packet = &line(&long)[0];
        let fitting = 128 * 1024 / packet.len();

        let logs = test.logs;
        logs.change_power_state(PmState::MINIMUM_AWAKE, PmState::SLEEP_READY);
        for _ in 0..3 * fitting {
            logger.log(packet).unwrap();
        }
        logs.change_power_state(PmState::ESSENTIAL_SERVICES_AWAKE, PmState::MINIMUM_AWAKE);
        settle();
        drop(logger);
        settle();
        socket.close();
        let packets = chunks(&socket.receive(usize::MAX));
        assert_eq!(packets[0], begin());
        let count = packets.iter().filter(|chunks| chunks.len() == 2).count();
        let lost: u64 = packets
            .iter()
            .filter(|chunks| chunks[0].0 == ChunkKey::LOG_PACKET_DROP_COUNT)
            .map(|chunks| u64::from_le_bytes(chunks[0].1[..].try_into().unwrap()))
            .sum();
        assert_eq!(count + lost as usize, 3 * fitting);
        test.stop();
    });
}

#[test]
fn returns_the_text() {
    simulation::run(|| {
        let test = Test::start(false);
        let logger = test.logger();
        let getter = test.getter();
        let mut buffer = [0; 0x8000];
        log(&logger, "nobody wants this\n");
        assert_eq!(getter.log(&mut buffer), Ok((0, 0)));

        getter.start_logging().unwrap();
        // The text needs several packets.
        let long = "0123456789é".repeat(100);
        log(&logger, &long);
        log(&logger, "\n");
        let (size, count) = getter.log(&mut buffer).unwrap();
        assert_eq!(buffer[..size as usize], *format!("{long}\n").as_bytes());
        assert_eq!(count, 0);
        assert_eq!(getter.log(&mut buffer), Ok((0, 0)));

        log(&logger, "0123456789");
        assert_eq!(getter.log(&mut buffer[..4]), Ok((4, 1)));
        for _ in 0..0x8000 / 10 + 3 {
            log(&logger, "0123456789");
        }
        assert_eq!(getter.log(&mut buffer), Ok((0x8000 / 10 * 10, 3)));

        // The server drops packets that are not complete.
        let packet = &line("text")[0];
        logger.log(&packet[..packet.len() - 1]).unwrap();
        logger.log(&packet[..4]).unwrap();
        logger.log(&[]).unwrap();
        logger.log(&[&packet[..], &[0]].concat()).unwrap();
        assert_eq!(getter.log(&mut buffer), Ok((0, 0)));

        getter.stop_logging().unwrap();
        log(&logger, "nobody wants this\n");
        assert_eq!(getter.log(&mut buffer), Ok((0, 0)));
        drop((logger, getter));
        test.stop();
    });
}
