// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The MTP interface of the USB device: two bulk endpoints and an interrupt endpoint.

use alloc::rc::Rc;
use core::cell::Cell;

use ams_haze::ptp::{
    USB_BULK_HIGH_SPEED_MAX_PACKET_LENGTH, USB_BULK_SUPER_SPEED_MAX_PACKET_LENGTH,
};
use ams_haze::{
    BUFFER_SIZE, Error, HeapUsage, INTERFACE_CLASS, INTERFACE_PROTOCOL, INTERFACE_SUBCLASS, Result,
    Transport, USB_PRODUCT_ID, USB_VENDOR_ID,
};
use bytemuck::bytes_of;
use nx::Horizon;
use nx::event::waiter_for;
use nx::services::usb::{
    ClassCode, DescriptorType, DeviceDescriptor, EndpointCompanionDescriptor, EndpointDescriptor,
    EndpointDirection, InterfaceDescriptor, State, TransferType,
};
use nx::services::usbds::{DeviceSpeed, Endpoint, Interface, UsbDs};
use nx::services::{DeviceBuffer, ServiceManager};

use crate::reactor::Reactor;

const US_ENGLISH: u16 = 0x0409;
const INTERRUPT_PACKET_SIZE: u16 = 0x18;

/// USB 2.0 and USB 3.0 capabilities.
#[rustfmt::skip]
const BINARY_OBJECT_STORE: [u8; 0x16] = [
    0x05, DescriptorType::BOS.0, 0x16, 0x00, 0x02,
    0x07, DescriptorType::DEVICE_CAPABILITY.0, 0x02, 0x02, 0x00, 0x00, 0x00,
    0x0A, DescriptorType::DEVICE_CAPABILITY.0, 0x03, 0x00, 0x0C, 0x00, 0x03, 0x00, 0x00, 0x00,
];

pub struct Session {
    read: Endpoint<Horizon>,
    write: Endpoint<Horizon>,
    // Never used, but a part of an MTP interface.
    _interrupt: Endpoint<Horizon>,
    // The endpoints close before their interface, and the interface before the device.
    _interface: Interface<Horizon>,
    usb: UsbDs<Horizon>,
    // Only empty while a transfer runs.
    received: Option<DeviceBuffer<Horizon>>,
    send: Option<DeviceBuffer<Horizon>>,
}

fn interface_descriptor(endpoint_count: u8) -> InterfaceDescriptor {
    InterfaceDescriptor {
        length: InterfaceDescriptor::LENGTH,
        descriptor_type: DescriptorType::INTERFACE,
        endpoint_count,
        class: ClassCode(INTERFACE_CLASS),
        subclass: INTERFACE_SUBCLASS,
        protocol: INTERFACE_PROTOCOL,
        ..InterfaceDescriptor::default()
    }
}

fn endpoint(
    address: u8,
    kind: TransferType,
    max_packet_size: u16,
    interval: u8,
) -> EndpointDescriptor {
    EndpointDescriptor {
        length: EndpointDescriptor::LENGTH,
        descriptor_type: DescriptorType::ENDPOINT,
        endpoint_address: address,
        attributes: kind.0,
        max_packet_size,
        interval,
    }
}

type Endpoints = (
    Interface<Horizon>,
    Endpoint<Horizon>,
    Endpoint<Horizon>,
    Endpoint<Horizon>,
);

/// Before 5.0.0. Returns the interface and the endpoints to write, read and interrupt.
fn create_interface(usb: &UsbDs<Horizon>) -> nx::Result<Endpoints> {
    let interface = usb.create_interface(&interface_descriptor(0), "usb")?;
    let bulk = |direction: EndpointDirection| {
        let size = USB_BULK_HIGH_SPEED_MAX_PACKET_LENGTH;
        interface.create_endpoint(&endpoint(direction.0, TransferType::BULK, size, 0))
    };
    let write = bulk(EndpointDirection::IN)?;
    let read = bulk(EndpointDirection::OUT)?;
    let interrupt = interface.create_endpoint(&endpoint(
        EndpointDirection::IN.0,
        TransferType::INTERRUPT,
        INTERRUPT_PACKET_SIZE,
        4,
    ))?;
    interface.enable()?;
    Ok((interface, write, read, interrupt))
}

/// Since 5.0.0.
fn register_interface(usb: &UsbDs<Horizon>) -> nx::Result<Endpoints> {
    let interface = usb.register_interface()?;
    let number = interface.number();
    let mut descriptor = interface_descriptor(3);
    descriptor.interface_number = number;
    descriptor.interface = usb.add_string("MTP")?;
    let write_address = EndpointDirection::IN.0 + number + 1;
    let read_address = EndpointDirection::OUT.0 + number + 1;
    let interrupt_address = EndpointDirection::IN.0 + number + 2;
    let interrupt = endpoint(
        interrupt_address,
        TransferType::INTERRUPT,
        INTERRUPT_PACKET_SIZE,
        6,
    );
    let companion = EndpointCompanionDescriptor {
        length: EndpointCompanionDescriptor::LENGTH,
        descriptor_type: DescriptorType::SS_ENDPOINT_COMPANION,
        max_burst: 0x0F,
        ..EndpointCompanionDescriptor::default()
    };
    let interrupt_companion = EndpointCompanionDescriptor {
        max_burst: 0,
        ..companion
    };

    for (speed, size) in [
        (DeviceSpeed::HIGH, USB_BULK_HIGH_SPEED_MAX_PACKET_LENGTH),
        (DeviceSpeed::SUPER, USB_BULK_SUPER_SPEED_MAX_PACKET_LENGTH),
    ] {
        let is_super = speed == DeviceSpeed::SUPER;
        let append = |data: &[u8]| interface.append_configuration_data(speed, data);
        append(bytes_of(&descriptor))?;
        for address in [write_address, read_address] {
            append(bytes_of(&endpoint(address, TransferType::BULK, size, 0)))?;
            if is_super {
                append(bytes_of(&companion))?;
            }
        }
        append(bytes_of(&interrupt))?;
        if is_super {
            append(bytes_of(&interrupt_companion))?;
        }
    }

    let write = interface.register_endpoint(write_address)?;
    let read = interface.register_endpoint(read_address)?;
    let interrupt = interface.register_endpoint(interrupt_address)?;
    interface.enable()?;
    Ok((interface, write, read, interrupt))
}

fn describe_device(usb: &UsbDs<Horizon>, serial_number: &str) -> nx::Result<()> {
    usb.add_languages(&[US_ENGLISH])?;
    let high_speed = DeviceDescriptor {
        length: DeviceDescriptor::LENGTH,
        descriptor_type: DescriptorType::DEVICE,
        usb_version: 0x0200,
        max_packet_size: 0x40,
        vendor_id: USB_VENDOR_ID,
        product_id: USB_PRODUCT_ID,
        device_version: 0x0100,
        manufacturer: usb.add_string("Nintendo")?,
        product: usb.add_string("Nintendo Switch")?,
        serial_number: usb.add_string(serial_number)?,
        configuration_count: 1,
        ..DeviceDescriptor::default()
    };
    let super_speed = DeviceDescriptor {
        usb_version: 0x0300,
        max_packet_size: 9,
        ..high_speed
    };
    usb.set_device_descriptor(DeviceSpeed::HIGH, &high_speed)?;
    usb.set_device_descriptor(DeviceSpeed::SUPER, &super_speed)?;
    usb.set_binary_object_store(&BINARY_OBJECT_STORE)
}

impl Session {
    pub fn open(sm: &ServiceManager<Horizon>, serial_number: &str) -> nx::Result<Self> {
        let usb = UsbDs::open(sm)?;
        let is_new = sm.version().at_least(5, 0, 0);
        let (interface, write, read, interrupt) = if is_new {
            describe_device(&usb, serial_number)?;
            let endpoints = register_interface(&usb)?;
            usb.enable()?;
            endpoints
        } else {
            create_interface(&usb)?
        };
        let received = Some(DeviceBuffer::new(&Horizon, BUFFER_SIZE)?);
        let send = Some(DeviceBuffer::new(&Horizon, BUFFER_SIZE)?);
        Ok(Self {
            read,
            write,
            _interrupt: interrupt,
            _interface: interface,
            usb,
            received,
            send,
        })
    }
}

/// The session together with what runs while it waits.
pub struct Link<'a> {
    session: Session,
    reactor: Reactor<'a>,
}

impl<'a> Link<'a> {
    pub fn new(session: Session, reactor: Reactor<'a>) -> Self {
        Self { session, reactor }
    }

    pub fn follow_heap(&mut self, heap: Rc<Cell<HeapUsage>>) {
        self.reactor.follow_heap(heap);
    }
}

/// Moves one buffer through an endpoint. The buffer is with the service in between, and a new one
/// takes its place if the transfer did not give it back.
fn transfer(
    usb: &UsbDs<Horizon>,
    reactor: &mut Reactor<'_>,
    endpoint: &mut Endpoint<Horizon>,
    buffer: &mut Option<DeviceBuffer<Horizon>>,
    size: usize,
) -> Result<usize> {
    reactor.check()?;
    if usb.state().map_err(|_| Error::Io)? != State::CONFIGURED {
        let state_change = usb.state_change_event();
        reactor.wait_for(waiter_for(state_change))?;
        state_change.clear().map_err(|_| Error::Io)?;
        return Err(Error::Io);
    }

    let owned = buffer.take().ok_or(Error::Io)?;
    let result = endpoint
        .start(owned, size)
        .map_err(|_| Error::Io)
        .and_then(|id| {
            let result = reactor
                .wait_for(waiter_for(endpoint.completion_event()))
                .and_then(|()| {
                    let _ = endpoint.completion_event().clear();
                    let report = endpoint.report().map_err(|_| Error::Io)?;
                    let entry = report.transfer(id).map_err(|_| Error::Io)?;
                    Ok(entry.transferred_size as usize)
                });
            *buffer = endpoint.take_buffer(id);
            result
        });
    if buffer.is_none() {
        match DeviceBuffer::new(&Horizon, BUFFER_SIZE) {
            Ok(new) => *buffer = Some(new),
            Err(error) => nx::sys::start::abort_with_result(error),
        }
    }
    result.map(|transferred| transferred.min(size))
}

impl Transport for Link<'_> {
    fn receive(&mut self) -> Result<usize> {
        let session = &mut self.session;
        transfer(
            &session.usb,
            &mut self.reactor,
            &mut session.read,
            &mut session.received,
            BUFFER_SIZE,
        )
    }

    fn received(&self) -> &[u8] {
        let buffer = self.session.received.as_ref();
        buffer.map_or(&[], |buffer| buffer.as_slice())
    }

    fn send_buffer(&mut self) -> &mut [u8] {
        let buffer = self.session.send.as_mut();
        buffer.map_or(&mut [], |buffer| buffer.as_mut_slice())
    }

    fn send(&mut self, length: usize) -> Result<()> {
        let session = &mut self.session;
        transfer(
            &session.usb,
            &mut self.reactor,
            &mut session.write,
            &mut session.send,
            length,
        )
        .map(drop)
    }
}
