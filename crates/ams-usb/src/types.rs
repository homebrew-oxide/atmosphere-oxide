// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Descriptors and numbers of USB and of the service.

use ams_os::MEMORY_PAGE_SIZE;
use ams_sf::values;
use bytemuck::{Pod, Zeroable};

/// The alignment of memory that the controller accesses.
#[doc(alias = "HwLimitDmaBufferAlignmentSize")]
pub const DMA_ALIGNMENT: usize = MEMORY_PAGE_SIZE;
#[doc(alias = "HwLimitDataCacheLineSize")]
pub const DATA_CACHE_LINE_SIZE: usize = 0x40;
#[doc(alias = "HwLimitMaxPortCount")]
pub const MAX_PORTS: usize = 4;

#[doc(alias = "UsbLimitMaxEndpointsCount")]
pub const MAX_ENDPOINTS: usize = 0x20;
#[doc(alias = "UsbLimitMaxEndpointPairCount")]
pub const MAX_ENDPOINT_PAIRS: usize = 0x10;

#[doc(alias = "DsLimitMaxConfigurationsPerDeviceCount")]
pub const MAX_CONFIGURATIONS: usize = 1;
#[doc(alias = "DsLimitMaxInterfacesPerConfigurationCount")]
pub const MAX_INTERFACES: usize = 4;
/// The number of UTF-16 units in a [`StringDescriptor`].
#[doc(alias = "DsLimitMaxNameSize")]
pub const MAX_NAME_LEN: usize = 0x40;
/// How many transfers an endpoint can have at a time.
#[doc(alias = "DsLimitRingSize")]
pub const RING_SIZE: usize = 8;

/// Lets the service pick the number of an interface.
#[doc(alias = "InterfaceNumberAuto")]
pub const AUTOMATIC_INTERFACE_NUMBER: u8 = MAX_INTERFACES as u8;
/// Lets the service pick the number of an endpoint to the host.
#[doc(alias = "EndpointAddressAutoIn")]
pub const AUTOMATIC_ENDPOINT_IN: u8 = endpoint_address::DEVICE_TO_HOST;
/// Lets the service pick the number of an endpoint from the host.
#[doc(alias = "EndpointAddressAutoOut")]
pub const AUTOMATIC_ENDPOINT_OUT: u8 = endpoint_address::HOST_TO_DEVICE;

/// Returns whether the controller can access memory at an address.
#[doc(alias = "IsDmaAligned")]
pub const fn is_dma_aligned(address: u64) -> bool {
    address.is_multiple_of(DMA_ALIGNMENT as u64)
}

/// Declares integers with named values. The service can send others.
macro_rules! numbers {
    ($($(#[$meta:meta])* pub struct $name:ident($type:ty) { $($(#[$value_meta:meta])* $value:ident = $number:expr,)+ })+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
        #[repr(transparent)]
        pub struct $name(pub $type);

        impl $name {
            $($(#[$value_meta])* pub const $value: Self = Self($number);)+
        }
    )+};
}

numbers! {
    /// The USB controller.
    pub struct ComplexId(u32) {
        #[doc(alias = "ComplexId_Tegra21x")]
        TEGRA21X = 2,
    }

    #[doc(alias = "UsbDescriptorType")]
    pub struct DescriptorType(u8) {
        DEVICE = 1,
        CONFIGURATION = 2,
        STRING = 3,
        INTERFACE = 4,
        ENDPOINT = 5,
        DEVICE_QUALIFIER = 6,
        OTHER_SPEED_CONFIGURATION = 7,
        INTERFACE_POWER = 8,
        OTG = 9,
        DEBUG = 10,
        INTERFACE_ASSOCIATION = 11,
        #[doc(alias = "UsbDescriptorType_Bos")]
        BINARY_OBJECT_STORE = 15,
        DEVICE_CAPABILITY = 16,
        HID = 33,
        REPORT = 34,
        PHYSICAL = 35,
        HUB = 41,
        ENDPOINT_COMPANION = 48,
        ISOCHRONOUS_ENDPOINT_COMPANION = 49,
    }

    /// The state of the device as the host sees it.
    #[doc(alias = "UsbState")]
    pub struct State(u32) {
        DETACHED = 0,
        ATTACHED = 1,
        POWERED = 2,
        DEFAULT = 3,
        ADDRESS = 4,
        CONFIGURED = 5,
        SUSPENDED = 6,
    }

    #[doc(alias = "UsbDeviceSpeed")]
    pub struct DeviceSpeed(u32) {
        INVALID = 0,
        LOW = 1,
        FULL = 2,
        HIGH = 3,
        SUPER = 4,
        SUPER_PLUS = 5,
    }

    #[doc(alias = "UsbEndpointDirection")]
    pub struct EndpointDirection(u32) {
        INVALID = 0,
        TO_DEVICE = 1,
        TO_HOST = 2,
        CONTROL = 3,
    }

    /// What became of a transfer.
    #[doc(alias = "UrbStatus")]
    pub struct TransferStatus(u32) {
        INVALID = 0,
        PENDING = 1,
        RUNNING = 2,
        FINISHED = 3,
        CANCELLED = 4,
        FAILED = 5,
    }
}

/// The parts of [`EndpointDescriptor::address`].
#[doc(alias = "UsbEndpointAddressMask")]
pub mod endpoint_address {
    #[doc(alias = "UsbEndpointAddressMask_EndpointNumber")]
    pub const NUMBER: u8 = 0xF;
    #[doc(alias = "UsbEndpointAddressMask_Dir")]
    pub const DIRECTION: u8 = 1 << 7;
    #[doc(alias = "UsbEndpointAddressMask_DirHostToDevice")]
    pub const HOST_TO_DEVICE: u8 = 0;
    #[doc(alias = "UsbEndpointAddressMask_DirDevicetoHost")]
    pub const DEVICE_TO_HOST: u8 = 1 << 7;
}

/// The parts of [`EndpointDescriptor::attributes`].
#[doc(alias = "UsbEndpointAttributeMask")]
pub mod endpoint_attributes {
    #[doc(alias = "UsbEndpointAttributeMask_XferType")]
    pub const TRANSFER_TYPE: u8 = 3;
    #[doc(alias = "UsbEndpointAttributeMask_XferTypeControl")]
    pub const CONTROL: u8 = 0;
    #[doc(alias = "UsbEndpointAttributeMask_XferTypeIsoc")]
    pub const ISOCHRONOUS: u8 = 1;
    #[doc(alias = "UsbEndpointAttributeMask_XferTypeBulk")]
    pub const BULK: u8 = 2;
    #[doc(alias = "UsbEndpointAttributeMask_XferTypeInt")]
    pub const INTERRUPT: u8 = 3;
}

/// The start of every descriptor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed)]
#[doc(alias = "UsbDescriptorHeader")]
pub struct DescriptorHeader {
    pub length: u8,
    pub descriptor_type: DescriptorType,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed)]
#[doc(alias = "UsbInterfaceDescriptor")]
pub struct InterfaceDescriptor {
    pub length: u8,
    pub descriptor_type: DescriptorType,
    pub interface_number: u8,
    pub alternate_setting: u8,
    pub endpoint_count: u8,
    pub interface_class: u8,
    pub interface_subclass: u8,
    pub interface_protocol: u8,
    pub interface_string: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed)]
#[doc(alias = "UsbEndpointDescriptor")]
pub struct EndpointDescriptor {
    pub length: u8,
    pub descriptor_type: DescriptorType,
    /// See [`endpoint_address`].
    pub address: u8,
    /// See [`endpoint_attributes`].
    pub attributes: u8,
    pub max_packet_size: u16,
    pub interval: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed)]
#[doc(alias = "UsbDeviceDescriptor")]
pub struct DeviceDescriptor {
    pub length: u8,
    pub descriptor_type: DescriptorType,
    /// The version of USB in decimal digits, such as `0x0200`.
    pub usb_version: u16,
    pub device_class: u8,
    pub device_subclass: u8,
    pub device_protocol: u8,
    pub max_packet_size: u8,
    pub vendor_id: u16,
    pub product_id: u16,
    pub device_version: u16,
    pub manufacturer_string: u8,
    pub product_string: u8,
    pub serial_number_string: u8,
    pub configuration_count: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed)]
#[doc(alias = "UsbConfigDescriptor")]
pub struct ConfigurationDescriptor {
    pub length: u8,
    pub descriptor_type: DescriptorType,
    pub total_length: u16,
    pub interface_count: u8,
    pub configuration_value: u8,
    pub configuration_string: u8,
    pub attributes: u8,
    /// In units of 2 mA.
    pub max_power: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed)]
#[doc(alias = "UsbEndpointCompanionDescriptor")]
pub struct EndpointCompanionDescriptor {
    pub length: u8,
    pub descriptor_type: DescriptorType,
    pub max_burst: u8,
    pub attributes: u8,
    pub bytes_per_interval: u16,
}

/// Text in UTF-16, or a list of languages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed)]
#[doc(alias = "UsbStringDescriptor")]
pub struct StringDescriptor {
    pub length: u8,
    pub descriptor_type: DescriptorType,
    pub data: [u16; MAX_NAME_LEN],
}

impl StringDescriptor {
    /// Makes a descriptor from UTF-16 units or language IDs.
    ///
    /// # Panics
    ///
    /// Panics if there are more than [`MAX_NAME_LEN`] units.
    pub const fn new(units: &[u16]) -> Self {
        let mut data = [0; MAX_NAME_LEN];
        let mut index = 0;
        while index < units.len() {
            data[index] = units[index];
            index += 1;
        }
        Self {
            length: (2 + 2 * units.len()) as u8,
            descriptor_type: DescriptorType::STRING,
            data,
        }
    }

    /// Makes a descriptor from ASCII text.
    ///
    /// # Panics
    ///
    /// Panics if the text has more than [`MAX_NAME_LEN`] bytes.
    pub const fn ascii(text: &[u8]) -> Self {
        let mut units = [0; MAX_NAME_LEN];
        let mut index = 0;
        while index < text.len() {
            units[index] = text[index] as u16;
            index += 1;
        }
        Self::new(units.split_at(text.len()).0)
    }
}

/// What the host asks for in a control transfer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed)]
#[doc(alias = "UsbCtrlRequest")]
pub struct ControlRequest {
    pub request_type: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub length: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct TransferReport {
    /// The number that the transfer got when it started.
    pub id: u32,
    pub requested_size: u32,
    pub transferred_size: u32,
    pub status: TransferStatus,
}

/// The transfers that ended since the last report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "UrbReport")]
pub struct Report {
    pub reports: [TransferReport; RING_SIZE],
    pub count: u32,
}

impl Report {
    /// Returns the entries that are in use.
    pub fn entries(&self) -> &[TransferReport] {
        &self.reports[..RING_SIZE.min(self.count as usize)]
    }
}

/// Names of a device in the form of old versions of the service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "DsVidPidBcd")]
pub struct DeviceNames {
    pub vendor_id: u16,
    pub product_id: u16,
    pub device_version: u16,
    pub manufacturer: [u8; DeviceNames::STRING_SIZE],
    pub product: [u8; DeviceNames::STRING_SIZE],
    pub serial_number: [u8; DeviceNames::STRING_SIZE],
}

impl DeviceNames {
    #[doc(alias = "DsString_Max")]
    pub const STRING_SIZE: usize = 0x20;
}

macro_rules! descriptor_sizes {
    ($($type:ident: $size:literal,)*) => {$(
        impl $type {
            /// The value for [`Self::length`].
            #[doc(alias = "UsbDescriptorSize")]
            pub const SIZE: u8 = $size;
        }

        const _: () = assert!(size_of::<$type>() == $type::SIZE as usize);
    )*};
}

descriptor_sizes! {
    InterfaceDescriptor: 9,
    EndpointDescriptor: 7,
    DeviceDescriptor: 18,
    ConfigurationDescriptor: 9,
    EndpointCompanionDescriptor: 6,
}

const _: () = {
    assert!(size_of::<DescriptorHeader>() == 2);
    assert!(size_of::<StringDescriptor>() == 0x82);
    assert!(size_of::<ControlRequest>() == 8);
    assert!(size_of::<TransferReport>() == 0x10);
    assert!(size_of::<Report>() == 0x84);
    assert!(size_of::<DeviceNames>() == 0x66);
};

impl EndpointDescriptor {
    #[doc(alias = "UsbGetEndpointNumber")]
    pub const fn number(&self) -> u8 {
        self.address & endpoint_address::NUMBER
    }

    #[doc(alias = "UsbEndpointIsHostToDevice")]
    pub const fn is_host_to_device(&self) -> bool {
        self.address & endpoint_address::DIRECTION == endpoint_address::HOST_TO_DEVICE
    }

    #[doc(alias = "UsbEndpointIsDeviceToHost")]
    pub const fn is_device_to_host(&self) -> bool {
        self.address & endpoint_address::DIRECTION == endpoint_address::DEVICE_TO_HOST
    }

    #[doc(alias = "GetUsbEndpointDirection")]
    pub const fn direction(&self) -> EndpointDirection {
        match self.is_device_to_host() {
            true => EndpointDirection::TO_HOST,
            false => EndpointDirection::TO_DEVICE,
        }
    }

    #[doc(alias = "UsbEndpointIsValid")]
    pub const fn is_valid(&self) -> bool {
        self.length >= Self::SIZE && self.address != 0
    }

    #[doc(alias = "UsbMarkEndpointInvalid")]
    pub const fn invalidate(&mut self) {
        self.length = 0;
        self.address = 0;
    }
}

/// Returns the address of an endpoint. Every direction except [`EndpointDirection::TO_HOST`] counts
/// as one to the device.
#[doc(alias = "UsbGetEndpointAddress")]
pub const fn endpoint_address_of(number: u8, direction: EndpointDirection) -> u8 {
    let number = number & endpoint_address::NUMBER;
    match direction {
        EndpointDirection::TO_HOST => number | endpoint_address::DEVICE_TO_HOST,
        _ => number | endpoint_address::HOST_TO_DEVICE,
    }
}

values!(ComplexId, State, DeviceSpeed, Report);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_have_a_number_and_a_direction() {
        let endpoint = |address| EndpointDescriptor {
            length: EndpointDescriptor::SIZE,
            address,
            ..EndpointDescriptor::default()
        };
        let mut to_host = endpoint(0x83);
        assert_eq!(to_host.number(), 3);
        assert_eq!(to_host.direction(), EndpointDirection::TO_HOST);
        assert!(to_host.is_device_to_host() && !to_host.is_host_to_device());
        assert_eq!(endpoint(0x03).direction(), EndpointDirection::TO_DEVICE);

        assert!(to_host.is_valid() && !endpoint(0).is_valid());
        to_host.invalidate();
        assert!(!to_host.is_valid());

        assert_eq!(endpoint_address_of(0x13, EndpointDirection::TO_HOST), 0x83);
        assert_eq!(endpoint_address_of(1, EndpointDirection::TO_DEVICE), 0x01);
        assert_eq!(endpoint_address_of(1, EndpointDirection::CONTROL), 0x01);
    }

    #[test]
    fn strings_have_the_length_of_their_text() {
        let text = StringDescriptor::ascii(b"htc usb");
        assert_eq!(text.length, 16);
        assert_eq!(
            bytemuck::bytes_of(&text)[..8],
            [16, 3, b'h', 0, b't', 0, b'c', 0]
        );
        let language = StringDescriptor::new(&[0x0409]);
        assert_eq!(bytemuck::bytes_of(&language)[..6], [4, 3, 9, 4, 0, 0]);
    }

    #[test]
    fn reports_only_have_valid_entries() {
        let mut report = Report::default();
        assert!(report.entries().is_empty());
        report.count = 100;
        assert_eq!(report.entries().len(), RING_SIZE);
    }
}
