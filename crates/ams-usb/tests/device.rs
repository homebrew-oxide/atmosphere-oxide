// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The client with a small service and a host that moves the bytes.

use std::collections::VecDeque;

use ams_common::TargetFirmware;
use ams_mem::StaticMemory;
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage, sleep};
use ams_os::{Mutex, set_target_firmware};
use ams_results::usb;
use ams_sf::*;
use ams_svc_user::{OwnedHandle, create_event, reset_signal, signal_event, simulation};
use ams_usb::interface::*;
use ams_usb::*;
use ams_util::TimeSpan;

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn spawn(main: impl FnOnce() + Send + 'static) -> JoinHandle {
    let storage = shared(ThreadStorage::<0x4000>::new());
    storage
        .spawn(&ThreadOptions::new("test", 16), main)
        .unwrap()
}

fn buffer() -> TransferBuffer {
    #[repr(C, align(0x1000))]
    struct Pages(StaticMemory<0x2000>);
    TransferBuffer::new(shared(Pages(StaticMemory::new())).0.take()).unwrap()
}

struct Signal {
    writable: OwnedHandle,
    readable: OwnedHandle,
}

impl Signal {
    fn new() -> Self {
        let (writable, readable) = create_event().unwrap();
        Self { writable, readable }
    }

    fn signal(&self) {
        signal_event(self.writable.raw()).unwrap();
    }

    fn handle(&self) -> Result<OutCopyHandle> {
        Ok(OutCopyHandle::Kept(self.readable.raw()))
    }
}

#[derive(Default)]
struct Queue {
    next_id: u32,
    running: VecDeque<TransferReport>,
    addresses: VecDeque<u64>,
    done: VecDeque<TransferReport>,
}

/// One direction of transfers in the service.
struct Pipe {
    queue: Mutex<Queue>,
    completion: Signal,
}

impl Pipe {
    fn new() -> Self {
        Self {
            queue: Mutex::new(Queue {
                next_id: 0x100,
                ..Queue::default()
            }),
            completion: Signal::new(),
        }
    }

    fn post(&self, size: u32, address: u64) -> Result<u32> {
        if !is_dma_aligned(address) {
            return Err(usb::ALIGNMENT_ERROR);
        }
        let mut queue = self.queue.lock();
        queue.next_id += 1;
        let id = queue.next_id;
        queue.running.push_back(TransferReport {
            id,
            requested_size: size,
            transferred_size: 0,
            status: TransferStatus::RUNNING,
        });
        queue.addresses.push_back(address);
        Ok(id)
    }

    fn report(&self) -> Result<Report> {
        let mut report = Report::default();
        let mut queue = self.queue.lock();
        while let Some(entry) = queue.done.pop_front() {
            report.reports[report.count as usize] = entry;
            report.count += 1;
        }
        Ok(report)
    }

    /// Ends the oldest transfer, after `access` had its memory.
    fn end(&self, status: TransferStatus, access: impl FnOnce(&mut [u8]) -> usize) {
        let mut queue = loop {
            let queue = self.queue.lock();
            if !queue.running.is_empty() {
                break queue;
            }
            drop(queue);
            sleep(TimeSpan::from_millis(1));
        };
        let mut entry = queue.running.pop_front().unwrap();
        let address = queue.addresses.pop_front().unwrap();
        let memory = match entry.requested_size {
            0 => &mut [],
            size => {
                let start = std::ptr::with_exposed_provenance_mut(address as usize);
                // SAFETY: The client gives its memory to the service until the transfer is over.
                unsafe { std::slice::from_raw_parts_mut(start, size as usize) }
            }
        };
        entry.transferred_size = access(memory) as u32;
        entry.status = status;
        queue.done.push_back(entry);
        self.completion.signal();
    }

    fn send(&self, data: &[u8]) {
        self.end(TransferStatus::FINISHED, |memory| {
            memory[..data.len()].copy_from_slice(data);
            data.len()
        });
    }

    fn receive(&self) -> Vec<u8> {
        let mut data = Vec::new();
        self.end(TransferStatus::FINISHED, |memory| {
            data.extend_from_slice(memory);
            memory.len()
        });
        data
    }

    fn cancel(&self) {
        let mut queue = self.queue.lock();
        queue.addresses.clear();
        while let Some(mut entry) = queue.running.pop_front() {
            entry.status = TransferStatus::CANCELLED;
            queue.done.push_back(entry);
        }
        self.completion.signal();
    }
}

struct FakeEndpoint {
    model: &'static Model,
    address: u8,
    pipe: Pipe,
}

struct FakeInterface {
    model: &'static Model,
    setup: Signal,
    packet: Mutex<ControlRequest>,
    control_in: Pipe,
    control_out: Pipe,
}

struct Model {
    log: Mutex<Vec<String>>,
    state_change: Signal,
    interface: Mutex<Option<&'static FakeInterface>>,
    endpoints: Mutex<Vec<&'static FakeEndpoint>>,
    ignores_cancel: Mutex<bool>,
}

impl Model {
    fn log(&self, entry: impl Into<String>) -> Result {
        self.log.lock().push(entry.into());
        Ok(())
    }

    fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.log.lock())
    }

    fn interface(&self) -> &'static FakeInterface {
        self.interface.lock().unwrap()
    }

    fn endpoint(&self, address: u8) -> &'static FakeEndpoint {
        let endpoints = self.endpoints.lock();
        endpoints
            .iter()
            .copied()
            .find(|endpoint| endpoint.address == address)
            .unwrap()
    }
}

struct Service(&'static Model);

impl IDsRootSession for Service {
    fn get_service(&self) -> Result<Object<dyn IDsService>> {
        Ok(Object::from_static(shared(Service(self.0))))
    }
}

impl IDsService for Service {
    fn bind(&self, complex_id: ComplexId, process: CopyHandle) -> Result {
        let entry = format!("bind {} {}", complex_id.0, process.0.is_some());
        self.0.log(entry)
    }

    fn register_interface(&self, number: u8) -> Result<Object<dyn IDsInterface>> {
        let interface = shared(FakeInterface {
            model: self.0,
            setup: Signal::new(),
            packet: Mutex::default(),
            control_in: Pipe::new(),
            control_out: Pipe::new(),
        });
        *self.0.interface.lock() = Some(interface);
        self.0.log(format!("interface {number}"))?;
        Ok(Object::from_static(interface))
    }

    fn get_state_change_event(&self) -> Result<OutCopyHandle> {
        self.0.state_change.handle()
    }

    fn get_state(&self) -> Result<State> {
        Ok(State::CONFIGURED)
    }

    fn clear_device_data(&self) -> Result {
        self.0.log("clear")
    }

    fn add_usb_string_descriptor(&self, descriptor: InBuffer<'_>) -> Result<u8> {
        let mut data = [0; 0x100];
        let size = descriptor.copy_to(&mut data);
        self.0.log(format!(
            "string {size:#x} {:x?}",
            &data[..usize::from(data[0])]
        ))?;
        Ok(3)
    }

    fn delete_usb_string_descriptor(&self, index: u8) -> Result {
        self.0.log(format!("delete string {index}"))
    }

    fn set_usb_device_descriptor(&self, descriptor: InBuffer<'_>, speed: DeviceSpeed) -> Result {
        let descriptor: DeviceDescriptor = descriptor.read(0).unwrap();
        let vendor = descriptor.vendor_id;
        self.0.log(format!("device {vendor:#x} {}", speed.0))
    }

    fn set_binary_object_store(&self, store: InBuffer<'_>) -> Result {
        self.0.log(format!("store {}", store.len()))
    }

    fn enable(&self) -> Result {
        self.0.log("enable")
    }

    fn disable(&self) -> Result {
        self.0.log("disable")
    }

    fn bind_complex_id_old(&self, complex_id: ComplexId) -> Result {
        self.0.log(format!("bind {}", complex_id.0))
    }

    fn bind_process_old(&self, process: CopyHandle) -> Result {
        self.0.log(format!("bind {}", process.0.is_some()))
    }

    fn register_interface_old(&self, number: u8) -> Result<Object<dyn IDsInterface>> {
        self.register_interface(number)
    }

    fn get_state_change_event_old(&self) -> Result<OutCopyHandle> {
        self.get_state_change_event()
    }

    fn get_state_old(&self) -> Result<State> {
        self.get_state()
    }

    fn clear_device_data_old(&self) -> Result {
        self.clear_device_data()
    }

    fn add_usb_string_descriptor_old(&self, descriptor: InBuffer<'_>) -> Result<u8> {
        self.add_usb_string_descriptor(descriptor)
    }

    fn delete_usb_string_descriptor_old(&self, index: u8) -> Result {
        self.delete_usb_string_descriptor(index)
    }

    fn set_usb_device_descriptor_old(
        &self,
        descriptor: InBuffer<'_>,
        speed: DeviceSpeed,
    ) -> Result {
        self.set_usb_device_descriptor(descriptor, speed)
    }

    fn set_binary_object_store_old(&self, store: InBuffer<'_>) -> Result {
        self.set_binary_object_store(store)
    }

    fn enable_old(&self) -> Result {
        self.enable()
    }

    fn disable_old(&self) -> Result {
        self.disable()
    }
}

impl IDsInterface for FakeInterface {
    fn register_endpoint(&self, address: u8) -> Result<Object<dyn IDsEndpoint>> {
        let endpoint = shared(FakeEndpoint {
            model: self.model,
            address,
            pipe: Pipe::new(),
        });
        self.model.endpoints.lock().push(endpoint);
        Ok(Object::from_static(endpoint))
    }

    fn get_setup_event(&self) -> Result<OutCopyHandle> {
        self.setup.handle()
    }

    fn get_setup_packet(&self, mut packet: OutBuffer<'_>) -> Result {
        assert!(packet.write(0, &*self.packet.lock()));
        Ok(())
    }

    fn ctrl_in_async(&self, size: u32, address: u64) -> Result<u32> {
        self.control_in.post(size, address)
    }

    fn ctrl_out_async(&self, size: u32, address: u64) -> Result<u32> {
        self.control_out.post(size, address)
    }

    fn get_ctrl_in_completion_event(&self) -> Result<OutCopyHandle> {
        self.control_in.completion.handle()
    }

    fn get_ctrl_in_urb_report(&self) -> Result<Report> {
        self.control_in.report()
    }

    fn get_ctrl_out_completion_event(&self) -> Result<OutCopyHandle> {
        self.control_out.completion.handle()
    }

    fn get_ctrl_out_urb_report(&self) -> Result<Report> {
        self.control_out.report()
    }

    fn ctrl_stall(&self) -> Result {
        self.model.log("stall")
    }

    fn append_configuration_data(&self, speed: DeviceSpeed, data: InBuffer<'_>) -> Result {
        self.model
            .log(format!("configuration {} {}", speed.0, data.len()))
    }

    fn enable_old(&self) -> Result {
        self.model.log("enable interface")
    }

    fn disable_old(&self) -> Result {
        self.model.log("disable interface")
    }

    fn ctrl_in_async_old(&self, size: u32, address: u64) -> Result<u32> {
        self.ctrl_in_async(size, address)
    }

    fn ctrl_out_async_old(&self, size: u32, address: u64) -> Result<u32> {
        self.ctrl_out_async(size, address)
    }

    fn get_ctrl_in_completion_event_old(&self) -> Result<OutCopyHandle> {
        self.get_ctrl_in_completion_event()
    }

    fn get_ctrl_in_urb_report_old(&self) -> Result<Report> {
        self.get_ctrl_in_urb_report()
    }

    fn get_ctrl_out_completion_event_old(&self) -> Result<OutCopyHandle> {
        self.get_ctrl_out_completion_event()
    }

    fn get_ctrl_out_urb_report_old(&self) -> Result<Report> {
        self.get_ctrl_out_urb_report()
    }

    fn ctrl_stall_old(&self) -> Result {
        self.ctrl_stall()
    }

    fn append_configuration_data_old(
        &self,
        interface_number: u8,
        speed: DeviceSpeed,
        data: InBuffer<'_>,
    ) -> Result {
        assert_eq!(interface_number, 1);
        self.append_configuration_data(speed, data)
    }
}

impl IDsEndpoint for FakeEndpoint {
    fn post_buffer_async(&self, size: u32, address: u64) -> Result<u32> {
        self.pipe.post(size, address)
    }

    fn cancel(&self) -> Result {
        if !*self.model.ignores_cancel.lock() {
            self.pipe.cancel();
        }
        Ok(())
    }

    fn get_completion_event(&self) -> Result<OutCopyHandle> {
        self.pipe.completion.handle()
    }

    fn get_urb_report(&self) -> Result<Report> {
        self.pipe.report()
    }

    fn stall(&self) -> Result {
        self.model.log(format!("stall {:#x}", self.address))
    }

    fn set_zlt(&self, zero_length_transfer: bool) -> Result {
        self.model.log(format!("zlt {zero_length_transfer}"))
    }
}

type Server = ServerManager<0, 2, 0, 2, 16>;

/// Runs `test` with a device on the old and the new version of the service.
fn with_device(test: fn(&'static DeviceStorage, Device, &'static Model)) {
    for firmware in [TargetFirmware::V10_2_0, TargetFirmware::V11_0_0] {
        simulation::run(|| {
            set_target_firmware(firmware);
            let model = shared(Model {
                log: Mutex::default(),
                state_change: Signal::new(),
                interface: Mutex::default(),
                endpoints: Mutex::default(),
                ignores_cancel: Mutex::new(false),
            });
            let server: &'static Server = shared(Server::new());
            let thread = spawn(|| server.run());
            let session = match firmware >= TargetFirmware::V11_0_0 {
                true => {
                    let root: Object<dyn IDsRootSession> =
                        Object::from_static(shared(Service(model)));
                    server.connect(root)
                }
                false => {
                    let root: Object<dyn IDsService> = Object::from_static(shared(Service(model)));
                    server.connect(root)
                }
            };
            let storage = shared(DeviceStorage::new());
            let device = storage
                .open_session(session.unwrap(), ComplexId::TEGRA21X)
                .unwrap();
            assert!(storage.is_open());
            test(storage, device, model);
            assert!(!storage.is_open());
            server.request_stop();
            thread.join();
        });
    }
}

fn is_old() -> bool {
    ams_os::target_firmware() < TargetFirmware::V11_0_0
}

#[test]
fn sets_up_the_device() {
    with_device(|storage, device, model| {
        let bind: &[_] = match is_old() {
            true => &["bind 2", "bind true"],
            false => &["bind 2 true"],
        };
        assert_eq!(model.take_log(), bind);
        assert_eq!(device.state(), Ok(State::CONFIGURED));
        assert!(!device.state_change_event().try_wait());
        model.state_change.signal();
        assert!(device.state_change_event().try_wait());

        device.clear_device_data().unwrap();
        assert_eq!(
            device.add_string_descriptor(&StringDescriptor::ascii(b"ab")),
            Ok(3)
        );
        device.delete_string_descriptor(3).unwrap();
        let descriptor = DeviceDescriptor {
            vendor_id: 0x057E,
            ..Default::default()
        };
        device
            .set_device_descriptor(&descriptor, DeviceSpeed::SUPER)
            .unwrap();
        device.set_binary_object_store(&[0; 22]).unwrap();
        assert_eq!(
            model.take_log(),
            [
                "clear",
                "string 0x82 [6, 3, 61, 0, 62, 0]",
                "delete string 3",
                "device 0x57e 4",
                "store 22",
            ]
        );

        assert_eq!(
            device.register_interface(4).unwrap_err(),
            usb::INVALID_PARAMETER.error()
        );
        let interface = device.register_interface(1).unwrap();
        interface
            .append_configuration_data(DeviceSpeed::HIGH, &[1, 2, 3])
            .unwrap();
        assert_eq!(model.take_log(), ["interface 1", "configuration 3 3"]);
        assert_eq!(interface.control_done(), Err(usb::OPERATION_DENIED));

        let endpoint = interface.register_endpoint(0x81).unwrap();
        assert_eq!((interface.number(), endpoint.address()), (1, 0x81));
        endpoint.stall().unwrap();
        endpoint.set_zero_length_transfer(true).unwrap();
        assert_eq!(model.take_log(), ["stall 0x81", "zlt true"]);

        device.enable().unwrap();
        assert_eq!(
            interface.register_endpoint(1).unwrap_err(),
            usb::OPERATION_DENIED
        );
        device.disable().unwrap();
        device.enable().unwrap();
        // The device is still open as long as the interface is there.
        drop(device);
        assert!(storage.is_open());
        let once: &[_] = match is_old() {
            true => &["enable interface", "enable", "disable", "disable interface"],
            false => &["enable", "disable"],
        };
        assert_eq!(model.take_log(), [once, once].concat());
        drop((interface, endpoint));
    });
}

#[test]
fn transfers_data() {
    with_device(|_, device, model| {
        let interface = device.register_interface(1).unwrap();
        let input = interface.register_endpoint(0x81).unwrap();
        let output = interface.register_endpoint(1).unwrap();
        device.enable().unwrap();

        let host = spawn(|| {
            let received = model.endpoint(0x81).pipe.receive();
            assert_eq!(received, b"hello");
            model.endpoint(1).pipe.send(b"world!");
            assert!(model.endpoint(0x81).pipe.receive().is_empty());
        });
        let mut memory = buffer();
        memory[..5].copy_from_slice(b"hello");
        assert_eq!(input.transfer(&mut memory, 5), Ok(5));
        assert_eq!(output.transfer(&mut memory, 0x2000), Ok(6));
        assert_eq!((&memory[..6], memory.len()), (&b"world!"[..], 0x2000));
        assert_eq!(input.transfer(&mut TransferBuffer::empty(), 0), Ok(0));
        host.join();

        // More than the buffer has.
        assert_eq!(
            input.transfer(&mut memory, 0x2001),
            Err(usb::INVALID_PARAMETER.error())
        );
        assert_eq!(memory.len(), 0x2000);
    });
}

#[test]
fn queues_transfers() {
    with_device(|_, device, model| {
        let interface = device.register_interface(1).unwrap();
        let endpoint = interface.register_endpoint(1).unwrap();
        let pipe = &model.endpoint(1).pipe;
        let mut buffers = [const { TransferBuffer::empty() }; RING_SIZE];
        let ids = buffers.each_mut().map(|memory| {
            *memory = buffer();
            let id = endpoint.start(memory, 0x1000).unwrap();
            assert!(memory.is_empty());
            id
        });
        let mut more = buffer();
        assert_eq!(endpoint.start(&mut more, 1), Err(usb::RESOURCE_BUSY));
        assert_eq!(more.len(), 0x2000);

        assert!(!endpoint.completion_event().try_wait());
        pipe.send(&[1]);
        pipe.send(&[2, 2]);
        assert!(endpoint.completion_event().try_wait());
        // The memory only comes back after a report.
        assert!(endpoint.take_buffer(ids[0]).is_none());
        let report = endpoint.report().unwrap();
        let sizes = report.entries().iter().map(|entry| entry.transferred_size);
        assert!(sizes.eq([1, 2]));
        assert_eq!(endpoint.take_buffer(ids[1]).unwrap()[..3], [2, 2, 0]);
        assert_eq!(endpoint.take_buffer(ids[0]).unwrap()[..3], [1, 0, 0]);
        assert!(endpoint.take_buffer(ids[0]).is_none());
        assert!(endpoint.take_buffer(ids[2]).is_none());

        endpoint.cancel().unwrap();
        assert_eq!(endpoint.report().unwrap().entries().len(), 6);
        assert!(
            ids[2..]
                .iter()
                .all(|&id| endpoint.take_buffer(id).is_some())
        );
    });
}

#[test]
fn cancels_transfers() {
    with_device(|_, device, model| {
        let interface = device.register_interface(1).unwrap();
        let endpoint = shared(interface.register_endpoint(1).unwrap());
        let other = spawn(|| {
            sleep(TimeSpan::from_millis(5));
            endpoint.cancel().unwrap();
            model.endpoint(1).pipe.end(TransferStatus::FAILED, |_| 0);
            model.endpoint(1).pipe.end(TransferStatus(9), |_| 0);
        });
        let mut memory = buffer();
        assert_eq!(endpoint.transfer(&mut memory, 8), Err(usb::INTERRUPTED));
        assert_eq!(memory.len(), 0x2000);
        assert_eq!(
            endpoint.transfer(&mut memory, 8),
            Err(usb::TRANSACTION_ERROR)
        );
        assert_eq!(memory.len(), 0x2000);
        // It is not clear if this one is over, so the memory stays away.
        assert_eq!(
            endpoint.transfer(&mut memory, 8),
            Err(usb::INTERNAL_STATE_ERROR)
        );
        assert!(memory.is_empty());
        other.join();
        // SAFETY: Nothing uses the reference any more.
        drop(unsafe { Box::from_raw(std::ptr::from_ref(endpoint).cast_mut()) });
    });
}

#[test]
fn waits_for_transfers_of_a_dropped_endpoint() {
    with_device(|_, device, model| {
        let interface = device.register_interface(1).unwrap();
        for ignores_cancel in [false, true] {
            *model.ignores_cancel.lock() = ignores_cancel;
            let endpoint = interface.register_endpoint(1).unwrap();
            endpoint.start(&mut buffer(), 8).unwrap();
            let start = simulation::now();
            drop(endpoint);
            let waited = simulation::now() - start;
            assert_eq!(waited >= TimeSpan::from_secs(1), ignores_cancel);
        }
    });
}

#[test]
fn closes_the_objects_of_the_service() {
    with_device(|_, device, _| {
        // The server has room for 16 objects.
        for _ in 0..20 {
            let interface = device.register_interface(1).unwrap();
            interface.register_endpoint(1).unwrap();
        }
    });
}

#[test]
fn answers_control_transfers() {
    with_device(|_, device, model| {
        let interface = device.register_interface(1).unwrap();
        device.enable().unwrap();
        let fake = model.interface();
        *fake.packet.lock() = ControlRequest {
            request_type: 0xC0,
            request: 5,
            value: 1,
            index: 2,
            length: 3,
        };
        fake.setup.signal();
        interface.setup_event().wait();
        interface.setup_event().clear();
        let packet = interface.setup_packet().unwrap();
        assert_eq!(packet, *fake.packet.lock());
        reset_signal(fake.setup.readable.raw()).unwrap_err();
        model.take_log();

        let host = spawn(|| {
            fake.control_out.send(b"data");
            assert!(fake.control_in.receive().is_empty());
            assert_eq!(fake.control_in.receive(), b"dat");
            assert!(fake.control_out.receive().is_empty());
            assert!(fake.control_in.receive().is_empty());
            // An error in the data and in the confirmation.
            fake.control_out.end(TransferStatus::FAILED, |_| 0);
            fake.control_in.receive();
            fake.control_out.end(TransferStatus::CANCELLED, |_| 0);
        });
        let mut memory = buffer();
        assert_eq!(interface.control_read(&mut memory, 0x40), Ok(4));
        assert_eq!(memory[..5], *b"data\0");
        assert_eq!(interface.control_write(&mut memory, 3), Ok(3));
        assert_eq!(interface.control_done(), Ok(()));
        assert!(model.take_log().is_empty());

        assert_eq!(
            interface.control_read(&mut memory, 0x40),
            Err(usb::TRANSACTION_ERROR)
        );
        assert_eq!(model.take_log(), ["stall"]);
        assert_eq!(
            interface.control_write(&mut memory, 3),
            Err(usb::INTERRUPTED)
        );
        assert_eq!(model.take_log(), ["stall"]);
        assert_eq!(memory.len(), 0x2000);
        host.join();
    });
}

#[test]
fn checks_the_alignment_of_memory() {
    #[repr(C, align(0x1000))]
    struct Pages(StaticMemory<0x3000>);
    let memory = shared(Pages(StaticMemory::new())).0.take();
    let (start, rest) = memory.split_at_mut(0x1800);
    assert_eq!(
        TransferBuffer::new(start).unwrap_err(),
        usb::ALIGNMENT_ERROR
    );
    let (middle, end) = rest.split_at_mut(0x800);
    assert_eq!(middle.len(), 0x800);
    let mut buffer = TransferBuffer::new(end).unwrap();
    assert_eq!(buffer.split_off(1).unwrap_err(), usb::ALIGNMENT_ERROR);
    assert_eq!(buffer.split_off(0x1000).unwrap().len(), 0);
    assert!(buffer.split_off(0x2000).is_err());
    assert_eq!(buffer.into_memory().len(), 0x1000);
}

#[test]
fn has_one_device_for_each_storage() {
    with_device(|storage, device, _| {
        let (session, _) = ams_svc_user::create_session(false, 0).unwrap();
        assert_eq!(
            storage
                .open_session(session, ComplexId::TEGRA21X)
                .unwrap_err(),
            usb::ALREADY_INITIALIZED
        );
        drop(device);
    });
}
