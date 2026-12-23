// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The commands of the service `usb:ds`. Most of them got another ID in 11.0.0.

use ams_sf::{CopyHandle, InBuffer, Object, OutBuffer, OutCopyHandle, Result, interface};

use crate::types::{ComplexId, DeviceSpeed, Report, State};

interface! {
    /// Since 11.0.0 this is the first object of the service.
    pub trait IDsRootSession(0x2EC38748) => DsRootSessionClient {
        [0, V11_0_0..] fn get_service(&self) -> Result<Object<dyn IDsService>>;
    }
}

interface! {
    /// The device.
    pub trait IDsService(0x306DB3C1) => DsServiceClient {
        [0, V11_0_0..] fn bind(&self, complex_id: ComplexId, process: CopyHandle) -> Result;
        [1, V11_0_0..] fn register_interface(&self, number: u8) -> Result<Object<dyn IDsInterface>>;
        [2, V11_0_0..] fn get_state_change_event(&self) -> Result<OutCopyHandle>;
        [3, V11_0_0..] fn get_state(&self) -> Result<State>;
        [4, V11_0_0..] fn clear_device_data(&self) -> Result;
        [5, V11_0_0..] fn add_usb_string_descriptor(&self, descriptor: InBuffer<'_>) -> Result<u8>;
        [6, V11_0_0..] fn delete_usb_string_descriptor(&self, index: u8) -> Result;
        [7, V11_0_0..] fn set_usb_device_descriptor(
            &self,
            descriptor: InBuffer<'_>,
            speed: DeviceSpeed,
        ) -> Result;
        [8, V11_0_0..] fn set_binary_object_store(&self, store: InBuffer<'_>) -> Result;
        [9, V11_0_0..] fn enable(&self) -> Result;
        [10, V11_0_0..] fn disable(&self) -> Result;

        [0, ..=V10_2_0] fn bind_complex_id_old(&self, complex_id: ComplexId) -> Result;
        [1, ..=V10_2_0] fn bind_process_old(&self, process: CopyHandle) -> Result;
        [2, ..=V10_2_0] fn register_interface_old(&self, number: u8)
            -> Result<Object<dyn IDsInterface>>;
        [3, ..=V10_2_0] fn get_state_change_event_old(&self) -> Result<OutCopyHandle>;
        [4, ..=V10_2_0] fn get_state_old(&self) -> Result<State>;
        [5, ..=V10_2_0] fn clear_device_data_old(&self) -> Result;
        [6, ..=V10_2_0] fn add_usb_string_descriptor_old(&self, descriptor: InBuffer<'_>)
            -> Result<u8>;
        [7, ..=V10_2_0] fn delete_usb_string_descriptor_old(&self, index: u8) -> Result;
        [8, ..=V10_2_0] fn set_usb_device_descriptor_old(
            &self,
            descriptor: InBuffer<'_>,
            speed: DeviceSpeed,
        ) -> Result;
        [9, ..=V10_2_0] fn set_binary_object_store_old(&self, store: InBuffer<'_>) -> Result;
        [10, ..=V10_2_0] fn enable_old(&self) -> Result;
        [11, ..=V10_2_0] fn disable_old(&self) -> Result;
    }
}

interface! {
    /// An interface of the device, with the endpoint for control transfers.
    pub trait IDsInterface(0x5632AFB2) => DsInterfaceClient {
        [0] fn register_endpoint(&self, address: u8) -> Result<Object<dyn IDsEndpoint>>;
        [1] fn get_setup_event(&self) -> Result<OutCopyHandle>;
        [2] fn get_setup_packet(&self, packet: OutBuffer<'_>) -> Result;

        [3, V11_0_0..] fn ctrl_in_async(&self, size: u32, address: u64) -> Result<u32>;
        [4, V11_0_0..] fn ctrl_out_async(&self, size: u32, address: u64) -> Result<u32>;
        [5, V11_0_0..] fn get_ctrl_in_completion_event(&self) -> Result<OutCopyHandle>;
        [6, V11_0_0..] fn get_ctrl_in_urb_report(&self) -> Result<Report>;
        [7, V11_0_0..] fn get_ctrl_out_completion_event(&self) -> Result<OutCopyHandle>;
        [8, V11_0_0..] fn get_ctrl_out_urb_report(&self) -> Result<Report>;
        [9, V11_0_0..] fn ctrl_stall(&self) -> Result;
        [10, V11_0_0..] fn append_configuration_data(&self, speed: DeviceSpeed, data: InBuffer<'_>)
            -> Result;

        [3, ..=V10_2_0] fn enable_old(&self) -> Result;
        [4, ..=V10_2_0] fn disable_old(&self) -> Result;
        [5, ..=V10_2_0] fn ctrl_in_async_old(&self, size: u32, address: u64) -> Result<u32>;
        [6, ..=V10_2_0] fn ctrl_out_async_old(&self, size: u32, address: u64) -> Result<u32>;
        [7, ..=V10_2_0] fn get_ctrl_in_completion_event_old(&self) -> Result<OutCopyHandle>;
        [8, ..=V10_2_0] fn get_ctrl_in_urb_report_old(&self) -> Result<Report>;
        [9, ..=V10_2_0] fn get_ctrl_out_completion_event_old(&self) -> Result<OutCopyHandle>;
        [10, ..=V10_2_0] fn get_ctrl_out_urb_report_old(&self) -> Result<Report>;
        [11, ..=V10_2_0] fn ctrl_stall_old(&self) -> Result;
        [12, ..=V10_2_0] fn append_configuration_data_old(
            &self,
            interface_number: u8,
            speed: DeviceSpeed,
            data: InBuffer<'_>,
        ) -> Result;
    }
}

interface! {
    /// An endpoint for all other transfers.
    pub trait IDsEndpoint(0x107E43A4) => DsEndpointClient {
        [0] fn post_buffer_async(&self, size: u32, address: u64) -> Result<u32>;
        [1] fn cancel(&self) -> Result;
        [2] fn get_completion_event(&self) -> Result<OutCopyHandle>;
        [3] fn get_urb_report(&self) -> Result<Report>;
        [4] fn stall(&self) -> Result;
        [5] fn set_zlt(&self, zero_length_transfer: bool) -> Result;
    }
}
