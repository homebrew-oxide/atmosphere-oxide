// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Sends 16 bytes over a loopback connection and gets their hash back. It needs `bsd:s`. The last
//! line is `TestSocket: ok`. A condition that does not hold ends the program, because the other side
//! of the connection would wait for ever.

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(target_os = "horizon")]
mod program {
    use core::net::{Ipv4Addr, SocketAddrV4};

    use ams_crypto::sha256;
    use ams_mem::{StaticHeap, StaticMemory};
    use ams_os::thread::{self, ThreadOptions, ThreadStorage};
    use ams_os::{ClearMode, Event, expect_success};
    use ams_sm::ServiceManager;
    use ams_socket::{Address, Config, Family, MessageFlags, Protocol, SocketType, Sockets};
    use ams_test_harness::{Runner, TestProgram, case, check_at, finish, print, require, stop};

    #[global_allocator]
    static HEAP: StaticHeap<0x10> = StaticHeap::new();

    /// What the service gets for the data of the sockets.
    #[repr(C, align(0x1000))]
    struct Pages(StaticMemory<0x10_0000>);

    static SOCKET_MEMORY: Pages = Pages(StaticMemory::new());
    static SOCKETS: Sockets = Sockets::new();

    static SERVER_THREAD: ThreadStorage<0x4000> = ThreadStorage::new();
    static SERVER_READY: Event = Event::new(false, ClearMode::Auto);

    const PORT: u16 = 23337;

    const TEST_MESSAGE: [u8; 0x10] = [
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE,
        0xFF,
    ];

    /// Returns the value of a call that the test cannot go on without.
    fn success<T>(result: Result<T, ams_socket::Errno>, call: &str) -> T {
        result.unwrap_or_else(|error| {
            print(format_args!("{call} failed: {error:?}"));
            check_at(false, call, file!(), line!());
            stop()
        })
    }

    fn stream() -> ams_socket::Socket<'static> {
        success(
            SOCKETS.socket(Family::INET, SocketType::STREAM, Protocol::IP),
            "Socket",
        )
    }

    fn address(ip: Ipv4Addr) -> Address {
        SocketAddrV4::new(ip, PORT).into()
    }

    fn server() {
        let listener = stream();
        print(format_args!("[Server]: Listen fd={}", listener.number()));

        success(listener.bind(&address(Ipv4Addr::UNSPECIFIED)), "Bind");
        print(format_args!("[Server]: Bind=0"));

        success(listener.listen(1), "Listen");
        print(format_args!("[Server]: Listen=0"));

        print(format_args!("[Server]: Ready"));
        SERVER_READY.signal();

        let (connection, _) = success(listener.accept(), "Accept");
        print(format_args!("[Server]: Conn fd={}", connection.number()));

        let mut received = [0; TEST_MESSAGE.len()];
        let size = success(
            connection.recv(&mut received, MessageFlags::empty()),
            "Recv",
        );
        require!(size == received.len());
        print(format_args!("[Server]: Received"));

        require!(received == TEST_MESSAGE);

        let hash = sha256(&received);
        let size = success(connection.send(&hash, MessageFlags::empty()), "Send");
        require!(size == hash.len());
        print(format_args!("[Server]: Sent"));

        drop((connection, listener));
        print(format_args!("[Server]: Closed"));
    }

    fn client() {
        let connection = stream();
        print(format_args!("[Client]: Conn fd={}", connection.number()));

        success(connection.connect(&address(Ipv4Addr::LOCALHOST)), "Connect");
        print(format_args!("[Client]: Connect=0"));

        let size = success(
            connection.send(&TEST_MESSAGE, MessageFlags::empty()),
            "Send",
        );
        require!(size == TEST_MESSAGE.len());
        print(format_args!("[Client]: Sent"));

        let mut received = [0; 32];
        let size = success(
            connection.recv(&mut received, MessageFlags::empty()),
            "Recv",
        );
        require!(size == received.len());
        print(format_args!("[Client]: Received"));

        require!(received == sha256(&TEST_MESSAGE));

        drop(connection);
        print(format_args!("[Client]: Closed"));
    }

    struct TestSocket;

    impl TestProgram for TestSocket {
        fn main() {
            let services = expect_success(ServiceManager::open());
            expect_success(SOCKETS.open(&services, &Config::SYSTEM, SOCKET_MEMORY.0.take()));

            case("socket test", || {
                let options = ThreadOptions::new("ServerThread", thread::DEFAULT_PRIORITY);
                let server_thread = expect_success(SERVER_THREAD.spawn(&options, server));

                SERVER_READY.wait();
                client();

                server_thread.join();
                print(format_args!("Successfully performed socket test!"));
            });

            SOCKETS.close();
            finish("TestSocket");
        }
    }

    ams_runtime::system_module!(Runner<TestSocket>, name = "TestSocket");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
