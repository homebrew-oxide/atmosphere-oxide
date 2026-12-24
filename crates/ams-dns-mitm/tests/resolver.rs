// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Programs look up hosts, some of which the user redirects.

use ams_dns_mitm::MODULE;
use ams_mitm_core::{initialization, run_modules, set_up};
use ams_mitm_mock::{KEY_SOURCES, MockConsole, emummc_partition};
use ams_os::{Mutex, set_target_firmware};
use ams_sf::*;
use ams_sm::{MitmProcessInfo, ServiceName};
use ams_sm_mock::{MockServices, spawn};
use ams_svc_user::simulation::{self, PROCESS_ID};

const NAME: ServiceName = ServiceName::new("sfdnsres");
/// The ID that the service manager reports for clients. Requests that the module sends itself have it,
/// and requests that it only passes on have the one from the kernel.
const REPORTED_ID: u64 = 0x1234;

type Call = (&'static str, u64, Vec<Vec<u8>>);

interface! {
    trait IReal(0) => RealClient {
        [2] fn host(
            &self,
            cancel_handle: u32,
            client: ClientProcessId,
            use_nsd_resolve: bool,
            name: InBuffer<'_>,
            host_entry: OutBuffer<'_>,
        ) -> Result<(u32, u32, u32)>;
        [3] fn host_by_address(&self, address: u32) -> Result<u32>;
        [6] fn address(
            &self,
            cancel_handle: u32,
            client: ClientProcessId,
            use_nsd_resolve: bool,
            node: InBuffer<'_>,
            service: InBuffer<'_>,
            hints: InBuffer<'_>,
            address_info: OutBuffer<'_>,
        ) -> Result<(u32, i32, u32)>;
        [10] fn host_with_options(
            &self,
            client: ClientProcessId,
            name: InAutoSelectBuffer<'_>,
            host_entry: OutAutoSelectBuffer<'_>,
            options_version: u32,
            options: InAutoSelectBuffer<'_>,
            option_count: u32,
        ) -> Result<(u32, i32, i32)>;
        [12] fn address_with_options(
            &self,
            client: ClientProcessId,
            node: InBuffer<'_>,
            service: InBuffer<'_>,
            hints: InBuffer<'_>,
            address_info: OutAutoSelectBuffer<'_>,
            options_version: u32,
            options: InAutoSelectBuffer<'_>,
            option_count: u32,
        ) -> Result<(u32, i32, i32, i32)>;
        [16] fn report(&self, client: ClientProcessId, data: InBuffer<'_>, version: u32) -> Result;
        [100] fn query(
            &self,
            client: ClientProcessId,
            node: InAutoSelectBuffer<'_>,
            service: InAutoSelectBuffer<'_>,
            hints: InAutoSelectBuffer<'_>,
            descriptor: u32,
            options_version: u32,
            options: InAutoSelectBuffer<'_>,
            option_count: u32,
        ) -> Result<(u32, i32, i32)>;
        [102] fn fetch(
            &self,
            client: ClientProcessId,
            query_id: u32,
            version: u32,
            address_info: OutAutoSelectBuffer<'_>,
        ) -> Result<(u32, i32, i32)>;
        [104] fn cancel(&self, client: ClientProcessId, query_id: u32) -> Result;
        [65000] fn reload(&self) -> Result;
    }
}

fn bytes<M: Transfer>(buffer: InBuffer<'_, M>) -> Vec<u8> {
    let mut bytes = vec![0; buffer.len()];
    buffer.copy_to(&mut bytes);
    bytes
}

#[derive(Default)]
struct Real {
    calls: Mutex<Vec<Call>>,
}

impl Real {
    fn add(&self, name: &'static str, client: ClientProcessId, data: &[Vec<u8>]) {
        self.calls.lock().push((name, client.0, data.to_vec()));
    }
}

impl IReal for Real {
    fn host(
        &self,
        cancel_handle: u32,
        client: ClientProcessId,
        _: bool,
        name: InBuffer<'_>,
        mut host_entry: OutBuffer<'_>,
    ) -> Result<(u32, u32, u32)> {
        self.add("host", client, &[bytes(name)]);
        Ok((1, cancel_handle, host_entry.copy_from(b"real") as u32))
    }

    fn host_by_address(&self, address: u32) -> Result<u32> {
        Ok(address + 1)
    }

    fn address(
        &self,
        _: u32,
        client: ClientProcessId,
        _: bool,
        node: InBuffer<'_>,
        _: InBuffer<'_>,
        _: InBuffer<'_>,
        _: OutBuffer<'_>,
    ) -> Result<(u32, i32, u32)> {
        self.add("address", client, &[bytes(node)]);
        Ok((1, 2, 3))
    }

    fn host_with_options(
        &self,
        client: ClientProcessId,
        name: InAutoSelectBuffer<'_>,
        _: OutAutoSelectBuffer<'_>,
        _: u32,
        _: InAutoSelectBuffer<'_>,
        _: u32,
    ) -> Result<(u32, i32, i32)> {
        self.add("host_with_options", client, &[bytes(name)]);
        Ok((1, 2, 3))
    }

    fn address_with_options(
        &self,
        client: ClientProcessId,
        node: InBuffer<'_>,
        _: InBuffer<'_>,
        _: InBuffer<'_>,
        _: OutAutoSelectBuffer<'_>,
        _: u32,
        _: InAutoSelectBuffer<'_>,
        _: u32,
    ) -> Result<(u32, i32, i32, i32)> {
        self.add("address_with_options", client, &[bytes(node)]);
        Ok((1, 2, 3, 4))
    }

    fn report(&self, client: ClientProcessId, _: InBuffer<'_>, _: u32) -> Result {
        self.add("report", client, &[]);
        Ok(())
    }

    /// The ID is the number after the descriptor. The queue is full without a descriptor.
    fn query(
        &self,
        client: ClientProcessId,
        node: InAutoSelectBuffer<'_>,
        service: InAutoSelectBuffer<'_>,
        hints: InAutoSelectBuffer<'_>,
        descriptor: u32,
        options_version: u32,
        options: InAutoSelectBuffer<'_>,
        option_count: u32,
    ) -> Result<(u32, i32, i32)> {
        assert_eq!((options_version, option_count), (7, 8));
        let data = [bytes(node), bytes(service), bytes(hints), bytes(options)];
        self.add("query", client, &data);
        Ok(match descriptor {
            0 => (u32::MAX, -1, 11),
            _ => (descriptor + 1, 0, 0),
        })
    }

    fn fetch(
        &self,
        client: ClientProcessId,
        query_id: u32,
        version: u32,
        mut address_info: OutAutoSelectBuffer<'_>,
    ) -> Result<(u32, i32, i32)> {
        assert_eq!(version, 3);
        self.add("fetch", client, &[query_id.to_be_bytes().into()]);
        if address_info.is_empty() {
            return Err(ams_results::svc::INVALID_SIZE);
        }
        Ok((address_info.copy_from(b"real") as u32, 0, 0))
    }

    fn cancel(&self, client: ClientProcessId, query_id: u32) -> Result {
        self.add("cancel", client, &[query_id.to_be_bytes().into()]);
        Err(ams_results::svc::INVALID_STATE)
    }

    fn reload(&self) -> Result {
        unreachable!()
    }
}

fn number(value: u32) -> [u8; 4] {
    value.to_be_bytes()
}

/// The list of addresses for 10.0.0.1 and port 80.
fn expected(flags: u32, socket_type: u32, protocol: u32, name: &[u8]) -> Vec<u8> {
    [
        &number(0xBEEF_CAFE)[..],
        &number(flags),
        &number(2),
        &number(socket_type),
        &number(protocol),
        &number(16),
        &[0, 2, 80, 0, 1, 0, 0, 10],
        &[0; 8],
        name,
        &[0; 5],
    ]
    .concat()
}

#[test]
fn hosts_go_to_other_addresses() {
    static MANAGER: MockServices = MockServices::new();
    static SERVER: ServerManager<1, 0x20> = ServerManager::new();
    let real: &'static Real = Box::leak(Box::default());
    let calls = || std::mem::take(&mut *real.calls.lock());

    let mut console = MockConsole::new();
    console.emummc = Some(emummc_partition(0x12));
    let settings =
        "[atmosphere]\nenable_dns_mitm_debug_log = u8!0x1\n[nsd]\nenvironment_identifier = str!dd1";
    console
        .sd_card
        .add("/atmosphere/config/system_settings.ini", settings)
        .add(
            "/atmosphere/hosts/emummc_0012.txt",
            "10.0.0.1 *.example.com",
        )
        .add("/atmosphere/hosts/emummc.txt", "10.0.0.2 *")
        .add("/atmosphere/logs/dns_mitm_debug.log", "before");
    let console: &'static MockConsole = Box::leak(Box::new(console));

    simulation::run(|| {
        set_target_firmware(TargetFirmware::V23_0_0);
        MANAGER.start();
        MANAGER.serve(NAME, &SERVER, Object::<dyn IReal>::from_static(real));
        set_up(console, KEY_SOURCES);
        initialization::start_initialize();
        core::mem::forget(spawn(|| run_modules(&[&MODULE])));
        let connect = || {
            let client = MitmProcessInfo {
                process_id: REPORTED_ID,
                program_id: 0x0100_0000_0001_0000,
                ..MitmProcessInfo::default()
            };
            RealClient::from(MANAGER.connect_as(NAME, client))
        };
        let client = connect();

        let log = console.sd_card.get("/atmosphere/logs/dns_mitm_startup.log");
        let expected_log = "DNS Mitm:
Creating /hosts/default.txt because it does not exist.
Adding defaults to redirection list.
Selecting hosts file...
Selected /hosts/emummc_0012.txt
Redirections:
    `*.example.com` -> 10.0.0.1
    `receive-dd1.er.srv.nintendo.net` -> 127.0.0.1
    `receive-dd1.dg.srv.nintendo.net` -> 127.0.0.1
";
        assert_eq!(String::from_utf8(log.unwrap()).unwrap(), expected_log);
        let default = console.sd_card.get("/atmosphere/hosts/default.txt");
        assert!(
            default
                .unwrap()
                .starts_with(b"# Nintendo telemetry servers\n")
        );

        // Hosts by their name.
        let host_entry = b"www.example.com\0\0\0\0\0\0\x02\0\x04\0\0\0\x01\x01\0\0\x0A";
        let mut output = [0x55; 0x40];
        let result = client.host(5, SendProcessId, true, b"www.example.com\0", &mut output);
        assert_eq!(result, Ok((0, 0, host_entry.len() as u32)));
        assert_eq!(output[..host_entry.len()], *host_entry);
        let result = client.host_with_options(
            SendProcessId,
            b"www.example.com\0",
            &mut output[..host_entry.len()],
            1,
            &[],
            0,
        );
        assert_eq!(result, Ok((0, -1, 28)), "the service needs four bytes more");
        assert_eq!(calls(), []);
        let result = client.host(5, SendProcessId, true, b"example.org\0", &mut output);
        assert_eq!((result, &output[..4]), (Ok((1, 5, 4)), &b"real"[..]));
        let result = client.host_with_options(SendProcessId, b"a\0", &mut output, 1, &[], 0);
        assert_eq!(result, Ok((1, 2, 3)));
        assert_eq!(client.host_by_address(1), Ok(2));

        // Addresses, with and without hints.
        let plain = expected(0, 1, 6, b"");
        let mut output = [0x55; 0x80];
        let node = b"a.example.com\0";
        let result = client.address(5, SendProcessId, true, node, b"80\0", &[], &mut output);
        assert_eq!(result, Ok((0, 0, plain.len() as u32)));
        assert_eq!(output[..plain.len()], plain);
        assert!(output[plain.len()..].iter().all(|&byte| byte == 0));
        let hints = [
            &number(0xBEEF_CAFE)[..],
            &number(4),
            &number(0),
            &number(2),
            &number(17),
            &[0; 13],
        ]
        .concat();
        let mut lookup = |node: &[u8], service: &[u8], hints: &[u8]| {
            let result = client.address_with_options(
                SendProcessId,
                node,
                service,
                hints,
                &mut output,
                1,
                &[],
                0,
            );
            let (size, error, host_error, errno) = result.unwrap();
            (output[..size as usize].to_vec(), error, host_error, errno)
        };
        let with_hints = expected(4, 2, 17, b"");
        assert_eq!(lookup(node, b"80\0", &hints), (with_hints, 0, 0, 0));
        // The client gets an error when it wants something else.
        assert_eq!(lookup(node, b"http\0", &[]), (vec![], 9, 0, 0));
        assert_eq!(lookup(node, b"80\0", &hints[..32]), (vec![], 4, 0, 0));
        let mut ipv6 = hints.clone();
        ipv6[11] = 28;
        assert_eq!(lookup(node, b"80\0", &ipv6), (vec![], 5, 0, 0));
        let host = |name: &[u8]| vec![name.to_vec()];
        assert_eq!(
            calls(),
            [
                ("host", PROCESS_ID, host(b"example.org\0")),
                ("host_with_options", PROCESS_ID, host(b"a\0")),
            ]
        );
        let result = client.address(5, SendProcessId, true, b"b\0", b"\0", &[], &mut [0; 8]);
        assert_eq!(result, Ok((1, 2, 3)));
        assert_eq!(calls(), [("address", PROCESS_ID, host(b"b\0"))]);
        assert_eq!(client.report(SendProcessId, b"data", 1), Ok(()));
        assert_eq!(calls(), []);

        // The real service only signals the end of lookups in the background.
        let query = |node: &[u8], service: &[u8], descriptor| {
            let options = b"options";
            let hints = &hints[..20];
            client.query(
                SendProcessId,
                node,
                service,
                hints,
                descriptor,
                7,
                options,
                8,
            )
        };
        let fetch = |query_id| {
            let mut output = [0x55; 0x80];
            let result = connect().fetch(SendProcessId, query_id, 3, &mut output);
            result.map(|(size, error, errno)| (output[..size as usize].to_vec(), error, errno))
        };
        assert_eq!(query(node, b"80\0", 0), Ok((u32::MAX, -1, 11)));
        assert_eq!(query(node, b"80\0", 3), Ok((4, 0, 0)));
        assert_eq!(query(node, b"http\0", 4), Ok((5, 0, 0)));
        assert_eq!(query(node, b"80\0", 5), Ok((6, 0, 0)));
        assert_eq!(query(b"other\0", b"80\0", 6), Ok((7, 0, 0)));
        let sent = |process_id, node: &[u8], service: &[u8]| {
            let hints = hints[..20].to_vec();
            let data = vec![node.to_vec(), service.to_vec(), hints, b"options".to_vec()];
            ("query", process_id, data)
        };
        let expected_calls = [
            sent(REPORTED_ID, node, b"80\0"),
            sent(REPORTED_ID, node, b"80\0"),
            sent(REPORTED_ID, node, b"http\0"),
            sent(REPORTED_ID, node, b"80\0"),
            sent(PROCESS_ID, b"other\0", b"80\0"),
        ];
        assert_eq!(calls(), expected_calls);
        let answer = expected(4, 2, 17, b"a.example.com");
        assert_eq!(fetch(4), Ok((answer, 0, 0)));
        assert_eq!(fetch(5), Ok((vec![], 9, 0)));
        assert_eq!(client.cancel(SendProcessId, 6), Ok(()));
        for query_id in [4, 6, 7] {
            assert_eq!(fetch(query_id), Ok((b"real".to_vec(), 0, 0)));
        }
        let error = client.cancel(SendProcessId, 7);
        assert_eq!(error, Err(ams_results::svc::INVALID_STATE));
        let call = |name, process_id, id| (name, process_id, vec![number(id).to_vec()]);
        let expected_calls = [
            call("fetch", REPORTED_ID, 4),
            call("fetch", REPORTED_ID, 5),
            call("cancel", REPORTED_ID, 6),
            call("fetch", PROCESS_ID, 4),
            call("fetch", PROCESS_ID, 6),
            call("fetch", PROCESS_ID, 7),
            call("cancel", PROCESS_ID, 7),
        ];
        assert_eq!(calls(), expected_calls);

        // A new file counts after a reload, also without the SD card.
        let hosts = "/atmosphere/hosts/emummc_0012.txt";
        console.sd_card.add(hosts, "10.0.0.3 other\r\n");
        client.reload().unwrap();
        let result = client.host(5, SendProcessId, true, b"other\0", &mut [0; 0x40]);
        assert_eq!(result, Ok((0, 0, 22)));
        let result = client.host(5, SendProcessId, true, node, &mut [0; 0x40]);
        assert_eq!(result, Ok((1, 5, 4)));
        let failure = ams_results::fs::SD_CARD_ACCESS_FAILED.into();
        console.sd_card.set_failure(Some(failure));
        client.reload().unwrap();
        let telemetry = b"receive-dd1.dg.srv.nintendo.net\0";
        let result = client.host(5, SendProcessId, true, telemetry, &mut [0; 0x40]);
        assert_eq!(result, Ok((0, 0, 48)));
        console.sd_card.set_failure(None);
        let hosts_file = console.sd_card.get(hosts).unwrap();
        assert_eq!(hosts_file, b"10.0.0.3 other\r\n");

        let log = console.sd_card.get("/atmosphere/logs/dns_mitm_debug.log");
        let log = String::from_utf8(log.unwrap()).unwrap();
        let start = "before\n---\n\
            [0100000000010000]: GetHostByNameRequest(www.example.com)\n\
            [0100000000010000]: Redirecting www.example.com to 10.0.0.1\n";
        assert!(log.starts_with(start), "{log}");
        for line in [
            "GetAddrInfoRequest(a.example.com, 80)",
            "GetAddrInfoRequestWithOptions(a.example.com, http)",
            "QueryAddrInfoRequestWithOptions(other, 80)",
            "Queued query with id 0x4",
        ] {
            assert!(log.contains(&format!("]: {line}\n")), "{line}");
        }
        for action in ["Redirecting", "Queueing query for redirecting"] {
            let line = format!("]: {action} a.example.com:80 to 10.0.0.1\n");
            assert!(log.contains(&line), "{line}");
        }
    });
}
