// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering::SeqCst};

use ams_mem::StaticMemory;
use ams_os::thread::{JoinHandle, ThreadOptions, ThreadStorage};
use ams_os::{ClearMode, Event, Mutex, RwLock, expect_success, wait_any};
use ams_results::htclow::{
    CANCELLED, INVALID_ARGUMENT, OUT_OF_MEMORY, USB_DRIVER_BUSY_ERROR, USB_DRIVER_RECEIVE_ERROR,
    USB_DRIVER_SEND_ERROR, USB_DRIVER_UNKNOWN_ERROR,
};
use ams_results::{Error, Result, usb};
use ams_sm::ServiceManager;
use ams_usb::{
    ComplexId, DescriptorType, Device, DeviceDescriptor, DeviceSpeed, DeviceStorage, Endpoint,
    EndpointCompanionDescriptor, EndpointDescriptor, Interface, InterfaceDescriptor, State,
    StringDescriptor, TransferBuffer, TransferStatus, endpoint_attributes,
};
use bytemuck::bytes_of;

use super::Driver;
use crate::control::DeviceInfo;
use crate::types::DriverType;

const TO_HOST: u8 = 0x81;
const FROM_HOST: u8 = 0x01;

/// The strings have the numbers from 1 to 4. Zero is the list of languages.
const LANGUAGES: StringDescriptor = StringDescriptor::new(&[0x0409]);
const MANUFACTURER: StringDescriptor = StringDescriptor::ascii(b"Nintendo");
const PRODUCT: StringDescriptor = StringDescriptor::ascii(b"NintendoSDK DevKit");
const INTERFACE_NAME: StringDescriptor = StringDescriptor::ascii(b"htc usb");

const fn device_descriptor(usb_version: u16, max_packet_size: u8) -> DeviceDescriptor {
    DeviceDescriptor {
        length: DeviceDescriptor::SIZE,
        descriptor_type: DescriptorType::DEVICE,
        usb_version,
        device_class: 0,
        device_subclass: 0,
        device_protocol: 0,
        max_packet_size,
        vendor_id: 0x057E,
        product_id: 0x3005,
        device_version: 0x0100,
        manufacturer_string: 1,
        product_string: 2,
        serial_number_string: 3,
        configuration_count: 1,
    }
}

const BINARY_OBJECT_STORE: [u8; 0x16] = [
    0x05,
    DescriptorType::BINARY_OBJECT_STORE.0,
    0x16,
    0x00,
    0x02,
    // USB 2.0 extension.
    0x07,
    DescriptorType::DEVICE_CAPABILITY.0,
    0x02,
    0x02,
    0x00,
    0x00,
    0x00,
    // SuperSpeed.
    0x0A,
    DescriptorType::DEVICE_CAPABILITY.0,
    0x03,
    0x00,
    0x0E,
    0x00,
    0x03,
    0x00,
    0x00,
    0x00,
];

const INTERFACE: InterfaceDescriptor = InterfaceDescriptor {
    length: InterfaceDescriptor::SIZE,
    descriptor_type: DescriptorType::INTERFACE,
    interface_number: 0,
    alternate_setting: 0,
    endpoint_count: 2,
    interface_class: 0xFF,
    interface_subclass: 0xFF,
    interface_protocol: 0xFF,
    interface_string: 4,
};

const fn endpoint_descriptor(address: u8, max_packet_size: u16) -> EndpointDescriptor {
    EndpointDescriptor {
        length: EndpointDescriptor::SIZE,
        descriptor_type: DescriptorType::ENDPOINT,
        address,
        attributes: endpoint_attributes::BULK,
        max_packet_size,
        interval: 0,
    }
}

const ENDPOINT_COMPANION: EndpointCompanionDescriptor = EndpointCompanionDescriptor {
    length: EndpointCompanionDescriptor::SIZE,
    descriptor_type: DescriptorType::ENDPOINT_COMPANION,
    max_burst: 0xF,
    attributes: 0,
    bytes_per_interval: 0,
};

/// Turns errors of the service into ones that callers know.
#[doc(alias = "ConvertUsbDriverResult")]
fn convert_error(error: Error) -> Error {
    match error {
        usb::RESOURCE_BUSY => USB_DRIVER_BUSY_ERROR,
        usb::MEM_ALLOC_FAILURE => OUT_OF_MEMORY,
        error if error.module() == usb::RESOURCE_BUSY.module() => USB_DRIVER_UNKNOWN_ERROR,
        error => error,
    }
}

/// One direction needs this much memory.
#[doc(alias = "UsbDmaBufferSize")]
const BUFFER_SIZE: usize = 0x8_0000;

/// Transfers up to a page have their own buffer. The cache is flushed for the whole buffer, and most
/// transfers are only a header.
const SMALL_SIZE: usize = 0x1000;

const STACK_SIZE: usize = 0x4000;

/// The memory that a [`UsbDriver`] shares with the controller.
#[derive(Debug)]
#[repr(C, align(0x1000))]
pub struct UsbMemory(StaticMemory<{ 2 * BUFFER_SIZE }>);

impl UsbMemory {
    /// This is for a `static`. It is too large for a stack.
    #[expect(clippy::large_unopt_stack_frames, clippy::new_without_default)]
    pub const fn new() -> Self {
        Self(StaticMemory::new())
    }
}

/// The memory for one direction.
struct Buffers {
    small: TransferBuffer,
    large: TransferBuffer,
}

impl Buffers {
    fn new(memory: &'static mut [u8]) -> Result<Self> {
        let mut small = TransferBuffer::new(memory)?;
        let large = small.split_off(SMALL_SIZE)?;
        Ok(Self { small, large })
    }

    /// Returns a buffer with at least `size` bytes. A buffer is gone if the controller did not give
    /// it back.
    fn for_size(&mut self, size: usize) -> Result<&mut TransferBuffer> {
        let buffer = if size <= SMALL_SIZE {
            &mut self.small
        } else {
            &mut self.large
        };
        if size > buffer.len() {
            return Err(INVALID_ARGUMENT);
        }
        Ok(buffer)
    }
}

/// What exists while the driver is open. The fields are dropped in this order, which disables the
/// device first.
struct Connection {
    device: Device,
    to_host: Endpoint,
    from_host: Endpoint,
    _interface: Interface,
}

impl Connection {
    #[doc(alias = "InitializeUsbInterface")]
    fn open(
        storage: &'static DeviceStorage,
        services: &ServiceManager,
        serial_number: &str,
    ) -> Result<Self> {
        let device = storage
            .open(services, ComplexId::TEGRA21X)
            .map_err(convert_error)?;
        Self::set_up(device, serial_number)
    }

    fn set_up(device: Device, serial_number: &str) -> Result<Self> {
        let serial_number = match serial_number {
            "" => "Corrupted S/N",
            text => text,
        };
        expect_success(device.clear_device_data());
        for string in [
            LANGUAGES,
            MANUFACTURER,
            PRODUCT,
            StringDescriptor::ascii(serial_number.as_bytes()),
            INTERFACE_NAME,
        ] {
            device.add_string_descriptor(&string)?;
        }
        for (usb_version, max_packet_size, speed) in [
            (0x0110, 0x40, DeviceSpeed::FULL),
            (0x0200, 0x40, DeviceSpeed::HIGH),
            // Here this is an exponent.
            (0x0300, 0x09, DeviceSpeed::SUPER),
        ] {
            let descriptor = device_descriptor(usb_version, max_packet_size);
            device.set_device_descriptor(&descriptor, speed)?;
        }
        device.set_binary_object_store(&BINARY_OBJECT_STORE)?;

        let interface = device.register_interface(0).map_err(convert_error)?;
        for (speed, max_packet_size) in [
            (DeviceSpeed::FULL, 0x40),
            (DeviceSpeed::HIGH, 0x200),
            (DeviceSpeed::SUPER, 0x400),
        ] {
            interface.append_configuration_data(speed, bytes_of(&INTERFACE))?;
            for address in [TO_HOST, FROM_HOST] {
                let descriptor = endpoint_descriptor(address, max_packet_size);
                interface.append_configuration_data(speed, bytes_of(&descriptor))?;
                if speed == DeviceSpeed::SUPER {
                    interface.append_configuration_data(speed, bytes_of(&ENDPOINT_COMPANION))?;
                }
            }
        }
        Ok(Self {
            to_host: interface
                .register_endpoint(TO_HOST)
                .map_err(convert_error)?,
            from_host: interface
                .register_endpoint(FROM_HOST)
                .map_err(convert_error)?,
            _interface: interface,
            device,
        })
    }

    #[doc(alias = "CancelUsbSendReceive")]
    fn cancel_transfers(&self) {
        // There is nothing to cancel if the service does not answer.
        let _ = self.to_host.cancel();
        let _ = self.from_host.cancel();
    }
}

/// Connects to a computer that the console is plugged into.
///
/// The computer sees a device with one interface. It has an endpoint for each direction, on which
/// headers and bodies of packets are separate transfers.
pub struct UsbDriver {
    memory: &'static UsbMemory,
    storage: DeviceStorage,
    connection: RwLock<Option<Connection>>,
    send_buffers: Mutex<Option<Buffers>>,
    receive_buffers: Mutex<Option<Buffers>>,
    /// The computer has configured the device.
    available: Event,
    /// Transfers fail until the next connection.
    is_cancelled: AtomicBool,
    indication_storage: ThreadStorage<STACK_SIZE>,
    indication_thread: Mutex<Option<JoinHandle>>,
    end_indication: Event,
}

impl UsbDriver {
    pub const fn new(memory: &'static UsbMemory) -> Self {
        Self {
            memory,
            storage: DeviceStorage::new(),
            connection: RwLock::new(None),
            send_buffers: Mutex::new(None),
            receive_buffers: Mutex::new(None),
            available: Event::new(false, ClearMode::Manual),
            is_cancelled: AtomicBool::new(false),
            indication_storage: ThreadStorage::new(),
            indication_thread: Mutex::new(None),
            end_indication: Event::new(false, ClearMode::Manual),
        }
    }

    fn take_memory(&self) -> Result {
        let mut send_buffers = self.send_buffers.lock();
        if send_buffers.is_none() {
            let (receive, send) = self.memory.0.take().split_at_mut(BUFFER_SIZE);
            *self.receive_buffers.lock() = Some(Buffers::new(receive)?);
            *send_buffers = Some(Buffers::new(send)?);
        }
        Ok(())
    }

    /// Follows the state of the cable.
    #[doc(alias = "UsbIndicationThreadFunction")]
    fn watch_state(&self) {
        let connection = self.connection.read();
        let Some(connection) = &*connection else {
            return;
        };
        let state_change = connection.device.state_change_event();
        while wait_any(&mut [state_change.into(), (&self.end_indication).into()]) == 0 {
            state_change.clear();
            match expect_success(connection.device.state()) {
                State::DETACHED | State::SUSPENDED => {
                    self.available.clear();
                    self.is_cancelled.store(true, SeqCst);
                    connection.cancel_transfers();
                }
                State::CONFIGURED => self.available.signal(),
                _ => {}
            }
        }
    }

    /// Transfers `size` bytes of `buffer`, and fails if it is less.
    fn transfer(&self, endpoint: &Endpoint, buffer: &mut TransferBuffer, size: usize) -> Result {
        let id = endpoint.start(buffer, size as u32)?;
        if self.is_cancelled.load(SeqCst) {
            // The other thread may have cancelled just before the start.
            let _ = endpoint.cancel();
        }
        let completion = endpoint.completion_event();
        loop {
            completion.wait();
            completion.clear();
            let report = endpoint.report()?;
            let Some(memory) = endpoint.take_buffer(id) else {
                continue;
            };
            *buffer = memory;
            let entry = report.entries().iter().find(|entry| entry.id == id);
            return match entry {
                Some(entry)
                    if entry.status == TransferStatus::FINISHED
                        && entry.transferred_size as usize == size =>
                {
                    Ok(())
                }
                _ => Err(usb::TRANSACTION_ERROR),
            };
        }
    }
}

impl Driver for UsbDriver {
    fn driver_type(&self) -> DriverType {
        DriverType::Usb
    }

    fn open(&'static self, device: &DeviceInfo) -> Result {
        self.take_memory()?;
        self.available.clear();
        self.end_indication.clear();
        let services = ServiceManager::open()?;
        let connection = Connection::open(&self.storage, &services, &device.serial_number)?;
        *self.connection.write() = Some(connection);

        let options = ThreadOptions::new("HtclowUsbIndication", 10);
        let thread = self
            .indication_storage
            .spawn(&options, || self.watch_state());
        *self.indication_thread.lock() = Some(expect_success(thread));
        let result = match &*self.connection.read() {
            Some(connection) => connection.device.enable(),
            None => Ok(()),
        };
        if result.is_err() {
            self.close();
        }
        result
    }

    #[doc(alias = "FinalizeUsbInterface")]
    fn close(&self) {
        self.end_indication.signal();
        if let Some(thread) = self.indication_thread.lock().take() {
            thread.join();
        }
        *self.connection.write() = None;
    }

    fn connect(&self, cancel: &Event) -> Result {
        if wait_any(&mut [(&self.available).into(), cancel.into()]) != 0 {
            return Err(CANCELLED);
        }
        self.available.clear();
        self.is_cancelled.store(false, SeqCst);
        // It is signaled before the call of `cancel`, which this may just have undone.
        if cancel.try_wait() {
            return Err(CANCELLED);
        }
        Ok(())
    }

    fn shut_down(&self) {
        self.cancel();
    }

    #[doc(alias = "SendUsb")]
    fn send(&self, data: &[u8]) -> Result {
        let connection = self.connection.read();
        let endpoint = &connection.as_ref().ok_or(USB_DRIVER_SEND_ERROR)?.to_host;
        let mut buffers = self.send_buffers.lock();
        let buffers = buffers.as_mut().ok_or(USB_DRIVER_SEND_ERROR)?;
        let buffer = buffers.for_size(data.len())?;
        buffer[..data.len()].copy_from_slice(data);
        self.transfer(endpoint, buffer, data.len())
            .map_err(|_| USB_DRIVER_SEND_ERROR)
    }

    #[doc(alias = "ReceiveUsb")]
    fn receive(&self, data: &mut [u8]) -> Result {
        let connection = self.connection.read();
        let endpoint = &connection
            .as_ref()
            .ok_or(USB_DRIVER_RECEIVE_ERROR)?
            .from_host;
        let mut buffers = self.receive_buffers.lock();
        let buffers = buffers.as_mut().ok_or(USB_DRIVER_RECEIVE_ERROR)?;
        let buffer = buffers.for_size(data.len())?;
        self.transfer(endpoint, buffer, data.len())
            .map_err(|_| USB_DRIVER_RECEIVE_ERROR)?;
        data.copy_from_slice(&buffer[..data.len()]);
        Ok(())
    }

    fn cancel(&self) {
        self.is_cancelled.store(true, SeqCst);
        if let Some(connection) = &*self.connection.read() {
            connection.cancel_transfers();
        }
    }

    fn suspend(&self) {
        self.close();
    }

    fn resume(&'static self, device: &DeviceInfo) {
        expect_success(self.open(device));
    }
}

impl fmt::Debug for UsbDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UsbDriver").finish_non_exhaustive()
    }
}
