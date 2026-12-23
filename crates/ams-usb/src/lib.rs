// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! USB with the console as the device and a computer as the host, over the service `usb:ds`.
//!
//! ```no_run
//! use ams_mem::StaticMemory;
//! use ams_sm::ServiceManager;
//! use ams_usb::*;
//!
//! // Buffers for transfers are whole pages.
//! #[repr(C, align(0x1000))]
//! struct Pages(StaticMemory<0x2000>);
//!
//! static MEMORY: Pages = Pages(StaticMemory::new());
//! static USB: DeviceStorage = DeviceStorage::new();
//!
//! # fn main() -> ams_sf::Result {
//! let services = ServiceManager::open()?;
//! let device = USB.open(&services, ComplexId::TEGRA21X)?;
//! device.clear_device_data()?;
//! let name = device.add_string_descriptor(&StringDescriptor::ascii(b"example"))?;
//! device.set_device_descriptor(
//!     &DeviceDescriptor {
//!         length: DeviceDescriptor::SIZE,
//!         descriptor_type: DescriptorType::DEVICE,
//!         usb_version: 0x0200,
//!         max_packet_size: 0x40,
//!         product_string: name,
//!         configuration_count: 1,
//!         ..Default::default()
//!     },
//!     DeviceSpeed::HIGH,
//! )?;
//! let interface = device.register_interface(0)?;
//! // The configuration for every speed goes here, with `append_configuration_data`.
//! let to_host = interface.register_endpoint(0x81)?;
//! device.enable()?;
//!
//! let mut buffer = TransferBuffer::new(MEMORY.0.take())?;
//! buffer[..5].copy_from_slice(b"hello");
//! to_host.transfer(&mut buffer, 5)?;
//! # Ok(())
//! # }
//! ```

#![no_std]
#![deny(unsafe_code)]

mod buffer;
mod device;
pub mod interface;
mod shared;
mod types;

pub use buffer::TransferBuffer;
pub use device::{Device, DeviceStorage, Endpoint, Interface};
pub use types::*;
