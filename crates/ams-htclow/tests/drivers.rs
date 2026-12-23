// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The drivers with small services in place of the USB controller and the network.

mod common;

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddrV4};

use ams_common::TargetFirmware;
use ams_htclow::*;
use ams_os::{ClearMode, ConditionVariable, Event, Mutex, set_target_firmware};
use ams_results::htclow::*;
use ams_sf::*;
use ams_sm::{IUserInterface, MitmProcessInfo, ServiceName};
use ams_socket::interface::IClient;
use ams_socket::{Address, Errno, Level, Protocol, Shutdown, SocketOption, Sockets};
use ams_svc_user::{
    OwnedHandle, connect_to_port, create_event, create_port, manage_named_port, signal_event,
    simulation,
};
use ams_usb::interface::*;
use ams_usb::{
    ComplexId, DeviceDescriptor, DeviceSpeed, Report, State, TransferReport, TransferStatus,
};
use ams_util::TimeSpan;
use common::{device, settle, shared, spawn};

/// Commands that the drivers do not use.
macro_rules! unused {
    ($(fn $name:ident($($argument:ty),*) -> $result:ty;)*) => {
        $(fn $name(&self, $(_: $argument),*) -> $result {
            unreachable!()
        })*
    };
}

const CONSOLE: Ipv4Addr = Ipv4Addr::new(192, 168, 0, 7);
const COMPUTER: Ipv4Addr = Ipv4Addr::new(192, 168, 0, 2);

fn address(ip: Ipv4Addr, port: u16) -> Address {
    SocketAddrV4::new(ip, port).into()
}

#[derive(Default)]
struct Entry {
    is_shut_down: bool,
    address: Address,
    accepted: VecDeque<()>,
    received: VecDeque<(Address, Vec<u8>)>,
}

#[derive(Default)]
struct NetworkState {
    last: i32,
    sockets: HashMap<i32, Entry>,
    sent: VecDeque<(i32, Vec<u8>)>,
}

/// A network with one computer, which the test plays.
#[derive(Default)]
struct Network {
    state: Mutex<NetworkState>,
    changed: ConditionVariable,
}

const DONE: Result<(i32, Errno)> = Ok((0, Errno::ESUCCESS));

impl Network {
    fn update<R>(&self, f: impl FnOnce(&mut NetworkState) -> R) -> R {
        let result = f(&mut self.state.lock());
        self.changed.notify_all();
        result
    }

    fn wait<R>(&self, mut f: impl FnMut(&mut NetworkState) -> Option<R>) -> R {
        let mut state = self.state.lock();
        loop {
            if let Some(value) = f(&mut state) {
                return value;
            }
            self.changed.wait(&mut state);
        }
    }

    /// Waits for the socket with this port.
    fn bound(&self, port: u16) -> i32 {
        self.wait(|state| {
            let mut sockets = state.sockets.iter();
            let is_bound = |entry: &Entry| entry.address == address(Ipv4Addr::UNSPECIFIED, port);
            sockets
                .find(|(_, entry)| is_bound(entry) && !entry.is_shut_down)
                .map(|(&number, _)| number)
        })
    }

    fn deliver(&self, socket: i32, data: &[u8]) {
        let entry = (address(COMPUTER, 20181), data.to_vec());
        self.update(|state| {
            let socket = state.sockets.get_mut(&socket).unwrap();
            socket.received.push_back(entry);
        });
    }

    fn next_sent(&self) -> (i32, Vec<u8>) {
        self.wait(|state| state.sent.pop_front())
    }
}

impl IClient for Network {
    unused! {
        fn socket(u32, u32, Protocol) -> Result<(i32, Errno)>;
        fn connect(i32, InAutoSelectBuffer<'_>) -> Result<(i32, Errno)>;
    }

    fn register_client(
        &self,
        config: ams_socket::interface::LibraryConfig,
        client: ClientProcessId,
        _memory_size: u64,
        _memory: CopyHandle,
    ) -> Result<u64> {
        assert_eq!(config.version, 7);
        Ok(client.0)
    }

    fn start_monitoring(&self, _client: AppletResourceUserId) -> Result {
        Ok(())
    }

    fn socket_exempt(&self, _: u32, _: u32, _: Protocol) -> Result<(i32, Errno)> {
        self.update(|state| {
            state.last += 1;
            state.sockets.insert(state.last, Entry::default());
            Ok((state.last, Errno::ESUCCESS))
        })
    }

    fn set_sock_opt(
        &self,
        _: i32,
        level: Level,
        option: SocketOption,
        value: InAutoSelectBuffer<'_>,
    ) -> Result<(i32, Errno)> {
        assert_eq!(value.read::<i32>(0), Some(1));
        let options = [
            (Level::SOCKET, SocketOption::SO_REUSEADDR),
            (Level::TCP, SocketOption::TCP_NODELAY),
        ];
        assert!(options.contains(&(level, option)));
        DONE
    }

    fn bind(&self, socket: i32, address: InAutoSelectBuffer<'_>) -> Result<(i32, Errno)> {
        let address = address.read(0).unwrap();
        self.update(|state| state.sockets.get_mut(&socket).unwrap().address = address);
        DONE
    }

    fn listen(&self, _: i32, backlog: i32) -> Result<(i32, Errno)> {
        assert_eq!(backlog, 1);
        DONE
    }

    fn accept(&self, socket: i32, mut peer: OutAutoSelectBuffer<'_>) -> Result<(i32, Errno, u32)> {
        let is_accepted = self.wait(|state| {
            let entry = state.sockets.get_mut(&socket).unwrap();
            let is_accepted = entry.accepted.pop_front().is_some();
            (is_accepted || entry.is_shut_down).then_some(is_accepted)
        });
        if !is_accepted {
            return Ok((-1, Errno::ECONNABORTED, 0));
        }
        peer.write(0, &address(COMPUTER, 50000));
        let (client, _) = self.socket_exempt(0, 0, Protocol::TCP)?;
        self.update(|state| {
            state.sockets.get_mut(&client).unwrap().address = address(CONSOLE, 20180);
        });
        Ok((client, Errno::ESUCCESS, 16))
    }

    fn get_sock_name(
        &self,
        socket: i32,
        mut address: OutAutoSelectBuffer<'_>,
    ) -> Result<(i32, Errno, u32)> {
        address.write(0, &self.state.lock().sockets[&socket].address);
        Ok((0, Errno::ESUCCESS, 16))
    }

    fn recv(&self, socket: i32, _: i32, mut data: OutAutoSelectBuffer<'_>) -> Result<(i32, Errno)> {
        let bytes = self.wait(|state| {
            let entry = state.sockets.get_mut(&socket).unwrap();
            let bytes = entry.received.pop_front().map(|(_, bytes)| bytes);
            bytes.or_else(|| entry.is_shut_down.then(Vec::new))
        });
        Ok((data.copy_from(&bytes) as i32, Errno::ESUCCESS))
    }

    fn recv_from(
        &self,
        socket: i32,
        _: i32,
        mut data: OutAutoSelectBuffer<'_>,
        mut sender: OutAutoSelectBuffer<'_>,
    ) -> Result<(i32, Errno, u32)> {
        let received = self.wait(|state| {
            let entry = state.sockets.get_mut(&socket).unwrap();
            let received = entry.received.pop_front().map(Some);
            received.or_else(|| entry.is_shut_down.then_some(None))
        });
        let Some((address, bytes)) = received else {
            return Ok((-1, Errno::ENOTCONN, 0));
        };
        sender.write(0, &address);
        Ok((data.copy_from(&bytes) as i32, Errno::ESUCCESS, 16))
    }

    /// Takes at most 0x30 bytes at once.
    fn send(&self, socket: i32, _: i32, data: InAutoSelectBuffer<'_>) -> Result<(i32, Errno)> {
        let mut bytes = vec![0; data.len()];
        data.copy_to(&mut bytes);
        bytes.truncate(0x30);
        let size = bytes.len() as i32;
        self.update(|state| state.sent.push_back((socket, bytes)));
        Ok((size, Errno::ESUCCESS))
    }

    fn send_to(
        &self,
        socket: i32,
        _: i32,
        data: InAutoSelectBuffer<'_>,
        target: InAutoSelectBuffer<'_>,
    ) -> Result<(i32, Errno)> {
        assert_eq!(target.read(0), Some(address(COMPUTER, 20181)));
        let mut bytes = vec![0; data.len()];
        data.copy_to(&mut bytes);
        self.update(|state| state.sent.push_back((socket, bytes)));
        Ok((data.len() as i32, Errno::ESUCCESS))
    }

    fn shutdown(&self, socket: i32, how: Shutdown) -> Result<(i32, Errno)> {
        assert_eq!(how, Shutdown::BOTH);
        self.update(|state| state.sockets.get_mut(&socket).unwrap().is_shut_down = true);
        DONE
    }

    fn close(&self, socket: i32) -> Result<(i32, Errno)> {
        self.update(|state| state.sockets.remove(&socket).unwrap());
        DONE
    }
}

/// Runs `test` with a driver for the sockets of a fake network.
fn with_network(test: impl FnOnce(&'static SocketDriver, &'static Network)) {
    #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
    #[repr(C, align(0x1000))]
    struct Page([u8; 0x1000]);

    simulation::run(|| {
        let network = shared(Network::default());
        let server = shared(ServerManager::<0, 16, 0x200>::new());
        let threads = [(); 6].map(|()| spawn(|| server.run()));
        let sockets = shared(Sockets::new());
        let pages = vec![Page([0; 0x1000]); SOCKET_MEMORY_SIZE / 0x1000].leak();
        sockets
            .open_with(&SOCKET_CONFIG, bytemuck::cast_slice_mut(pages), || {
                server.connect(Object::<dyn IClient>::from_static(network))
            })
            .unwrap();
        let driver = shared(SocketDriver::new(sockets));
        driver.open(&device()).unwrap();
        test(driver, network);
        driver.close();
        assert!(network.state.lock().sockets.is_empty());
        sockets.close();
        server.request_stop();
        for thread in threads {
            thread.join();
        }
    });
}

fn never() -> &'static Event {
    shared(Event::new(false, ClearMode::Manual))
}

/// Connects the computer while the driver waits for it, and returns the socket.
fn connect(driver: &'static SocketDriver, network: &'static Network) -> i32 {
    let thread = spawn(|| driver.connect(never()).unwrap());
    let server = network.bound(20180);
    network.update(|state| {
        let server = state.sockets.get_mut(&server).unwrap();
        server.accepted.push_back(());
    });
    thread.join();
    network.wait(|state| {
        let mut sockets = state.sockets.iter();
        sockets
            .find(|(_, entry)| entry.address == address(CONSOLE, 20180))
            .map(|(&number, _)| number)
    })
}

#[test]
fn sockets_exchange_data() {
    with_network(|driver, network| {
        assert_eq!(driver.send(&[1]), Err(SOCKET_SEND_ERROR));
        assert_eq!(driver.receive(&mut [0]), Err(SOCKET_RECEIVE_ERROR));
        let client = connect(driver, network);

        // Both directions go on until everything is there.
        let data: Vec<u8> = (0..0x70).collect();
        driver.send(&data).unwrap();
        let parts = [0..0x30, 0x30..0x60, 0x60..0x70];
        for part in parts.clone() {
            assert_eq!(network.next_sent(), (client, data[part].to_vec()));
        }
        for part in parts {
            network.deliver(client, &data[part]);
        }
        let mut received = [0; 0x70];
        driver.receive(&mut received).unwrap();
        assert_eq!(received[..], data);

        // Cancelling ends a call that waits, and all later ones.
        let thread = spawn(|| {
            assert_eq!(driver.receive(&mut [0; 4]), Err(SOCKET_RECEIVE_ERROR));
        });
        settle();
        driver.cancel();
        thread.join();
        assert_eq!(driver.receive(&mut [0; 4]), Err(SOCKET_RECEIVE_ERROR));
        driver.shut_down();

        // There can be another connection.
        connect(driver, network);
        driver.shut_down();
    });
}

#[test]
fn waiting_for_a_socket_ends() {
    with_network(|driver, network| {
        let cancel = never();
        let thread = spawn(|| assert!(driver.connect(cancel).is_err()));
        network.bound(20180);
        settle();
        cancel.signal();
        driver.cancel();
        thread.join();
        assert_eq!(driver.connect(cancel), Err(CANCELLED));
    });
}

#[test]
fn asks_for_the_connection_after_sleep() {
    with_network(|driver, network| {
        // Nothing to ask for.
        driver.suspend();
        driver.resume(&device());
        connect(driver, network);
        assert!(network.state.lock().sent.is_empty());

        driver.shut_down();
        driver.suspend();
        driver.resume(&device());
        connect(driver, network);
        let (_, request) = network.next_sent();
        assert_eq!(request.len(), 0x100);
        assert_eq!(request[..4], 0x834C_775Au32.to_le_bytes());
        let text = str::from_utf8(&request[0x20..]).unwrap();
        assert!(text.contains("\"Address\" : \"192.168.0.7\",\r\n  \"Port\" : 20180,"));

        // This is over once the computer had its chance.
        driver.shut_down();
        connect(driver, network);
        assert!(network.state.lock().sent.is_empty());
        driver.shut_down();
    });
}

#[test]
fn computers_find_the_console() {
    with_network(|_, network| {
        let query = |data_len: u32| {
            let mut query = 0xB48F_5C51u32.to_le_bytes().to_vec();
            query.extend([0, 0, 0, 0, 0, 0, 0, 5]);
            query.extend(data_len.to_le_bytes());
            query.resize(0x20, 0);
            query
        };
        let socket = network.bound(20181);
        network.deliver(socket, &query(0));
        let (sender, answer) = network.next_sent();
        assert_eq!((sender, answer.len()), (socket, 0x100));
        assert_eq!(answer[..4], 0xA6F7_FA96u32.to_le_bytes());

        // It ignores what it does not know, and bodies with another size.
        network.deliver(socket, &[]);
        network.deliver(socket, &query(0)[..0x1F]);
        network.deliver(socket, &query(u32::MAX));
        network.deliver(socket, &[0xFF; 0x20]);
        network.deliver(socket, &query(0x10));
        network.deliver(socket, &[0; 0xF]);
        settle();
        assert!(network.state.lock().sent.is_empty());
        network.deliver(socket, &query(0x10));
        network.deliver(socket, &[0xFF; 0x10]);
        assert_eq!(network.next_sent(), (socket, answer));
    });
}

struct Signal(OwnedHandle, OwnedHandle);

impl Signal {
    fn new() -> Self {
        let (writable, readable) = create_event().unwrap();
        Self(writable, readable)
    }

    fn signal(&self) {
        signal_event(self.0.raw()).unwrap();
    }

    fn handle(&self) -> Result<OutCopyHandle> {
        Ok(OutCopyHandle::Kept(self.1.raw()))
    }
}

struct Pipe {
    address: u8,
    /// The transfer that runs, and the ones that are over.
    transfers: Mutex<(u32, Option<TransferReport>, Vec<TransferReport>)>,
    completion: Signal,
}

impl Pipe {
    fn new(address: u8) -> Self {
        Self {
            address,
            transfers: Mutex::default(),
            completion: Signal::new(),
        }
    }

    fn end(&self, status: TransferStatus, size: impl FnOnce(u32) -> u32) -> bool {
        let mut transfers = self.transfers.lock();
        let Some(mut report) = transfers.1.take() else {
            return false;
        };
        report.status = status;
        report.transferred_size = size(report.requested_size);
        transfers.2.push(report);
        self.completion.signal();
        true
    }

    /// Waits for a transfer and lets it end with `size` bytes.
    fn finish(&self, size: u32) {
        while !self.end(TransferStatus::FINISHED, |_| size) {
            ams_os::thread::sleep(TimeSpan::from_millis(1));
        }
    }

    fn requested_size(&self) -> u32 {
        loop {
            if let Some(report) = &self.transfers.lock().1 {
                return report.requested_size;
            }
            ams_os::thread::sleep(TimeSpan::from_millis(1));
        }
    }
}

impl IDsEndpoint for &'static Pipe {
    unused! {
        fn stall() -> Result;
        fn set_zlt(bool) -> Result;
    }

    fn post_buffer_async(&self, size: u32, address: u64) -> Result<u32> {
        assert_eq!(address % 0x1000, 0);
        let mut transfers = self.transfers.lock();
        transfers.0 += 1;
        let id = transfers.0;
        let report = TransferReport {
            id,
            requested_size: size,
            transferred_size: 0,
            status: TransferStatus::RUNNING,
        };
        assert!(transfers.1.replace(report).is_none());
        Ok(id)
    }

    fn cancel(&self) -> Result {
        self.end(TransferStatus::CANCELLED, |_| 0);
        Ok(())
    }

    fn get_completion_event(&self) -> Result<OutCopyHandle> {
        self.completion.handle()
    }

    fn get_urb_report(&self) -> Result<Report> {
        let mut report = Report::default();
        for entry in self.transfers.lock().2.drain(..) {
            report.reports[report.count as usize] = entry;
            report.count += 1;
        }
        Ok(report)
    }
}

struct Controller {
    log: Mutex<Vec<String>>,
    configuration: Mutex<HashMap<u32, Vec<u8>>>,
    state: Mutex<State>,
    state_change: Signal,
    to_host: Pipe,
    from_host: Pipe,
}

impl Controller {
    fn log(&self, entry: impl Into<String>) -> Result {
        self.log.lock().push(entry.into());
        Ok(())
    }

    fn set_state(&self, state: State) {
        *self.state.lock() = state;
        self.state_change.signal();
    }
}

impl IDsRootSession for &'static Controller {
    fn get_service(&self) -> Result<Object<dyn IDsService>> {
        Ok(Object::from_static(shared(*self)))
    }
}

impl IDsService for &'static Controller {
    unused! {
        fn delete_usb_string_descriptor(u8) -> Result;
        fn bind_complex_id_old(ComplexId) -> Result;
        fn bind_process_old(CopyHandle) -> Result;
        fn register_interface_old(u8) -> Result<Object<dyn IDsInterface>>;
        fn get_state_change_event_old() -> Result<OutCopyHandle>;
        fn get_state_old() -> Result<State>;
        fn clear_device_data_old() -> Result;
        fn add_usb_string_descriptor_old(InBuffer<'_>) -> Result<u8>;
        fn delete_usb_string_descriptor_old(u8) -> Result;
        fn set_usb_device_descriptor_old(InBuffer<'_>, DeviceSpeed) -> Result;
        fn set_binary_object_store_old(InBuffer<'_>) -> Result;
        fn enable_old() -> Result;
        fn disable_old() -> Result;
    }

    fn bind(&self, complex_id: ComplexId, _: CopyHandle) -> Result {
        self.log(format!("bind {}", complex_id.0))
    }

    fn register_interface(&self, number: u8) -> Result<Object<dyn IDsInterface>> {
        self.log(format!("interface {number}"))?;
        Ok(Object::from_static(shared(*self)))
    }

    fn get_state_change_event(&self) -> Result<OutCopyHandle> {
        self.state_change.handle()
    }

    fn get_state(&self) -> Result<State> {
        Ok(*self.state.lock())
    }

    fn clear_device_data(&self) -> Result {
        self.configuration.lock().clear();
        self.log("clear")
    }

    fn add_usb_string_descriptor(&self, descriptor: InBuffer<'_>) -> Result<u8> {
        let mut data = [0; 0x100];
        descriptor.copy_to(&mut data);
        let characters = data[2..usize::from(data[0])].iter().step_by(2);
        self.log(characters.map(|&byte| byte as char).collect::<String>())?;
        Ok(1)
    }

    fn set_usb_device_descriptor(&self, descriptor: InBuffer<'_>, speed: DeviceSpeed) -> Result {
        let descriptor: DeviceDescriptor = descriptor.read(0).unwrap();
        let (vendor, product) = (descriptor.vendor_id, descriptor.product_id);
        self.log(format!("device {} {vendor:x}:{product:x}", speed.0))
    }

    fn set_binary_object_store(&self, store: InBuffer<'_>) -> Result {
        self.log(format!("store {:#x}", store.len()))
    }

    fn enable(&self) -> Result {
        self.log("enable")
    }

    fn disable(&self) -> Result {
        self.log("disable")
    }
}

impl IDsInterface for &'static Controller {
    unused! {
        fn get_setup_packet(OutBuffer<'_>) -> Result;
        fn ctrl_in_async(u32, u64) -> Result<u32>;
        fn ctrl_out_async(u32, u64) -> Result<u32>;
        fn get_ctrl_in_urb_report() -> Result<Report>;
        fn get_ctrl_out_urb_report() -> Result<Report>;
        fn ctrl_stall() -> Result;
        fn enable_old() -> Result;
        fn disable_old() -> Result;
        fn ctrl_in_async_old(u32, u64) -> Result<u32>;
        fn ctrl_out_async_old(u32, u64) -> Result<u32>;
        fn get_ctrl_in_completion_event_old() -> Result<OutCopyHandle>;
        fn get_ctrl_in_urb_report_old() -> Result<Report>;
        fn get_ctrl_out_completion_event_old() -> Result<OutCopyHandle>;
        fn get_ctrl_out_urb_report_old() -> Result<Report>;
        fn ctrl_stall_old() -> Result;
        fn append_configuration_data_old(u8, DeviceSpeed, InBuffer<'_>) -> Result;
    }

    fn register_endpoint(&self, address: u8) -> Result<Object<dyn IDsEndpoint>> {
        let controller: &'static Controller = self;
        let pipes = [&controller.to_host, &controller.from_host];
        let pipe = pipes.into_iter().find(|pipe| pipe.address == address);
        Ok(Object::from_static(shared(pipe.unwrap())))
    }

    fn get_setup_event(&self) -> Result<OutCopyHandle> {
        self.state_change.handle()
    }

    fn get_ctrl_in_completion_event(&self) -> Result<OutCopyHandle> {
        self.state_change.handle()
    }

    fn get_ctrl_out_completion_event(&self) -> Result<OutCopyHandle> {
        self.state_change.handle()
    }

    fn append_configuration_data(&self, speed: DeviceSpeed, data: InBuffer<'_>) -> Result {
        let mut bytes = vec![0; data.len()];
        data.copy_to(&mut bytes);
        let size = bytes[0].into();
        let mut configuration = self.configuration.lock();
        let configuration = configuration.entry(speed.0).or_default();
        configuration.extend(&bytes[..size]);
        Ok(())
    }
}

/// A service manager that knows only the controller.
struct Services(OwnedHandle);

impl IUserInterface for Services {
    unused! {
        fn register_service(ServiceName, u32, bool) -> Result<OutMoveHandle>;
        fn unregister_service(ServiceName) -> Result;
        fn install_mitm(ServiceName) -> Result<(OutMoveHandle, OutMoveHandle)>;
        fn uninstall_mitm(ServiceName) -> Result;
        fn acknowledge_mitm_session(ServiceName) -> Result<(MitmProcessInfo, OutMoveHandle)>;
        fn has_mitm(ServiceName) -> Result<bool>;
        fn wait_mitm(ServiceName) -> Result;
        fn declare_future_mitm(ServiceName) -> Result;
        fn clear_future_mitm(ServiceName) -> Result;
        fn has_service(ServiceName) -> Result<bool>;
        fn wait_service(ServiceName) -> Result;
    }

    fn register_client(&self, _: ClientProcessId) -> Result {
        Ok(())
    }

    fn get_service(&self, name: ServiceName) -> Result<OutMoveHandle> {
        assert_eq!(name, ServiceName::new("usb:ds"));
        connect_to_port(self.0.raw()).map(Into::into)
    }

    fn detach_client(&self, _: ClientProcessId) -> Result {
        Ok(())
    }
}

fn with_controller(test: impl FnOnce(&'static UsbDriver, &'static Controller)) {
    static MEMORY: UsbMemory = UsbMemory::new();
    static DRIVER: UsbDriver = UsbDriver::new(&MEMORY);

    simulation::run(|| {
        set_target_firmware(TargetFirmware::V11_0_0);
        let controller = shared(Controller {
            log: Mutex::default(),
            configuration: Mutex::default(),
            state: Mutex::new(State::DETACHED),
            state_change: Signal::new(),
            to_host: Pipe::new(0x81),
            from_host: Pipe::new(0x01),
        });
        let (port, client_port) = create_port(4, false, None).unwrap();
        let server = shared(ServerManager::<1, 8, 0, 4, 16>::new());
        server.register_object(
            port,
            Object::<dyn IDsRootSession>::from_static(shared(controller)),
        );
        let services = shared(TipcServer::<1, 8, 0x10>::new());
        let port = manage_named_port(c"sm:", 8).unwrap().unwrap();
        let object = Object::<dyn IUserInterface>::from_static(shared(Services(client_port)));
        services.register_object(0, port, object);
        let threads = [spawn(|| server.run()), spawn(|| services.run(0))];
        test(&DRIVER, controller);
        server.request_stop();
        services.request_stop();
        for thread in threads {
            thread.join();
        }
        manage_named_port(c"sm:", 0).unwrap();
    });
}

#[test]
fn usb() {
    with_controller(|driver, controller| {
        assert_eq!(driver.send(&[1]), Err(USB_DRIVER_SEND_ERROR));
        driver.open(&device()).unwrap();
        assert_eq!(
            std::mem::take(&mut *controller.log.lock()),
            [
                "bind 2",
                "clear",
                "\u{9}",
                "Nintendo",
                "NintendoSDK DevKit",
                "XAW1",
                "htc usb",
                "device 2 57e:3005",
                "device 3 57e:3005",
                "device 4 57e:3005",
                "store 0x16",
                "interface 0",
                "enable",
            ]
        );
        let configuration = |size: u16| {
            let [low, high] = size.to_le_bytes();
            let companion: &[u8] = if size == 0x400 {
                &[6, 0x30, 15, 0, 0, 0]
            } else {
                &[]
            };
            let mut bytes = vec![9, 4, 0, 0, 2, 0xFF, 0xFF, 0xFF, 4];
            for address in [0x81, 0x01] {
                bytes.extend([7, 5, address, 2, low, high, 0]);
                bytes.extend(companion);
            }
            bytes
        };
        for (speed, size) in [(2, 0x40), (3, 0x200), (4, 0x400)] {
            assert_eq!(controller.configuration.lock()[&speed], configuration(size));
        }

        let thread = spawn(|| driver.connect(never()).unwrap());
        controller.set_state(State::CONFIGURED);
        thread.join();
        for size in [0x20, 0x1000, 0x1001, 0x3E000] {
            let thread = spawn(move || {
                driver.send(&vec![0; size]).unwrap();
                driver.receive(&mut vec![0; size]).unwrap();
            });
            for pipe in [&controller.to_host, &controller.from_host] {
                assert_eq!(pipe.requested_size(), size as u32);
                pipe.finish(size as u32);
            }
            thread.join();
        }
        assert_eq!(driver.send(&vec![0; 0x8_0000]), Err(INVALID_ARGUMENT));

        // A computer can send less than what the console waits for.
        let thread = spawn(|| {
            let result = driver.receive(&mut [0; 0x20]);
            assert_eq!(result, Err(USB_DRIVER_RECEIVE_ERROR));
        });
        controller.from_host.finish(0x1F);
        thread.join();

        // Someone pulls out the cable during a transfer.
        let thread = spawn(|| {
            let result = driver.receive(&mut [0; 0x20]);
            assert_eq!(result, Err(USB_DRIVER_RECEIVE_ERROR));
        });
        controller.from_host.requested_size();
        controller.set_state(State::DETACHED);
        thread.join();
        assert_eq!(driver.send(&[0; 0x20]), Err(USB_DRIVER_SEND_ERROR));

        // The driver waits for the next connection until it is cancelled.
        let cancel = never();
        let thread = spawn(|| assert_eq!(driver.connect(cancel), Err(CANCELLED)));
        settle();
        cancel.signal();
        driver.cancel();
        thread.join();

        controller.log.lock().clear();
        driver.suspend();
        assert_eq!(*controller.log.lock(), ["disable"]);
        driver.resume(&device());
        let thread = spawn(|| driver.connect(never()).unwrap());
        controller.set_state(State::CONFIGURED);
        thread.join();
        let thread = spawn(|| driver.send(&[0; 0x20]).unwrap());
        controller.to_host.finish(0x20);
        thread.join();
        driver.close();
    });
}
