// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The device, its interfaces and their endpoints.

use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use ams_common::TargetFirmware;
use ams_os::{ClearMode, KernelEvent, Mutex, target_firmware};
use ams_results::{Result, usb};
use ams_sf::client::NewObject;
use ams_sf::{Connection, Domain, ObjectId, Session};
use ams_sm::{ServiceManager, ServiceName};
use ams_svc::Handle;
use ams_svc_user::OwnedHandle;
use ams_util::TimeSpan;
use bytemuck::Zeroable;

use crate::buffer::{TransferBuffer, Transfers};
use crate::interface::{DsEndpointClient, DsInterfaceClient, DsRootSessionClient, DsServiceClient};
use crate::shared::{Shared, Slot};
use crate::types::{
    ComplexId, ControlRequest, DeviceDescriptor, DeviceSpeed, MAX_INTERFACES, Report, State,
    StringDescriptor,
};

/// An object of the service. Dropping this does not close the object, [`Service::close`] does.
struct Remote<'a> {
    domain: &'a Domain,
    id: ObjectId,
}

impl<'a> Connection for Remote<'a> {
    type Object = Self;

    fn session(&self) -> Handle {
        self.domain.root().session()
    }

    fn object_id(&self) -> Option<ObjectId> {
        Some(self.id)
    }

    fn pointer_buffer_size(&self) -> u16 {
        self.domain.root().pointer_buffer_size()
    }

    fn object(&self, object: NewObject) -> Option<Self> {
        match object {
            NewObject::Domain(id) => Some(Self {
                domain: self.domain,
                id,
            }),
            NewObject::Session(_) => None,
        }
    }
}

/// 11.0.0 changed the IDs of most commands.
fn has_new_commands() -> bool {
    target_firmware() >= TargetFirmware::V11_0_0
}

/// Calls the variant of a command that the version of the system has.
macro_rules! versioned {
    ($client:expr, $new:ident | $old:ident ($($argument:expr),*)) => {
        match has_new_commands() {
            true => $client.$new($($argument),*),
            false => $client.$old($($argument),*),
        }
    };
}

/// The service does not return handles or objects that it should.
fn expect<T>(value: Option<T>) -> Result<T> {
    value.ok_or(usb::INTERNAL_STATE_ERROR)
}

fn event(handle: Option<OwnedHandle>) -> Result<KernelEvent> {
    let readable = expect(handle)?;
    Ok(KernelEvent::from_handles(
        Some(readable),
        None,
        ClearMode::Manual,
    ))
}

/// What the device and its interfaces and endpoints share.
#[derive(Debug)]
struct Service {
    domain: Domain,
    id: ObjectId,
    state_change: KernelEvent,
    is_enabled: AtomicBool,
    /// The interfaces, which old versions need to enable one by one.
    interfaces: Mutex<[Option<ObjectId>; MAX_INTERFACES]>,
}

impl Service {
    fn open(session: OwnedHandle, complex_id: ComplexId) -> Result<Self> {
        let domain = Session::new(session)?.into_domain()?;
        let root = expect(domain.root().object_id())?;
        let id = match has_new_commands() {
            true => {
                let id = root;
                let client = DsRootSessionClient::from(Remote {
                    domain: &domain,
                    id,
                });
                expect(client.get_service()?)?.connection().id
            }
            false => root,
        };
        let client = DsServiceClient::from(Remote {
            domain: &domain,
            id,
        });
        let process = Handle::CURRENT_PROCESS;
        if has_new_commands() {
            client.bind(complex_id, process)?;
        } else {
            client.bind_complex_id_old(complex_id)?;
            client.bind_process_old(process)?;
        }
        let state_change = event(versioned!(
            client,
            get_state_change_event | get_state_change_event_old()
        )?)?;
        Ok(Self {
            domain,
            id,
            state_change,
            is_enabled: AtomicBool::new(false),
            interfaces: Mutex::new([None; MAX_INTERFACES]),
        })
    }

    fn remote(&self, id: ObjectId) -> Remote<'_> {
        Remote {
            domain: &self.domain,
            id,
        }
    }

    /// Closes an object. If this fails, the service does so at the end of the session.
    fn close(&self, id: ObjectId) {
        let _ = self.domain.close_object(id);
    }

    fn client(&self) -> DsServiceClient<Remote<'_>> {
        self.remote(self.id).into()
    }

    fn is_enabled(&self) -> bool {
        self.is_enabled.load(Relaxed)
    }

    /// Runs a command on every interface, for versions that need this.
    fn for_each_interface(
        &self,
        command: impl Fn(DsInterfaceClient<Remote<'_>>) -> Result,
    ) -> Result {
        if has_new_commands() {
            return Ok(());
        }
        let interfaces = *self.interfaces.lock();
        let mut interfaces = interfaces.into_iter().flatten();
        interfaces.try_for_each(|id| command(self.remote(id).into()))
    }

    fn enable(&self) -> Result {
        if !self.is_enabled() {
            self.for_each_interface(|interface| interface.enable_old())?;
        }
        versioned!(self.client(), enable | enable_old())?;
        self.is_enabled.store(true, Relaxed);
        Ok(())
    }

    fn disable(&self) -> Result {
        versioned!(self.client(), disable | disable_old())?;
        if self.is_enabled() {
            self.for_each_interface(|interface| interface.disable_old())?;
        }
        self.is_enabled.store(false, Relaxed);
        Ok(())
    }
}

/// Memory for an open [`Device`], which must be a `static`.
pub struct DeviceStorage(Slot<Service>);

impl DeviceStorage {
    pub const fn new() -> Self {
        Self(Slot::new())
    }

    /// Connects to the service `usb:ds`.
    ///
    /// # Errors
    ///
    /// [`usb::ALREADY_INITIALIZED`] if a device in this storage is still open, or one of its
    /// interfaces or endpoints.
    #[doc(alias = "Initialize")]
    pub fn open(&'static self, services: &ServiceManager, id: ComplexId) -> Result<Device> {
        self.open_session(services.get_service(ServiceName::new("usb:ds"))?, id)
    }

    /// Like [`Self::open`], with a session that the program has already.
    pub fn open_session(&'static self, session: OwnedHandle, id: ComplexId) -> Result<Device> {
        let slot = self.0.reserve().ok_or(usb::ALREADY_INITIALIZED)?;
        let service = Service::open(session, id)?;
        Ok(Device(slot.fill(service)))
    }

    /// Returns whether a device is open.
    #[doc(alias = "IsInitialized")]
    pub fn is_open(&self) -> bool {
        !self.0.is_free()
    }
}

impl Default for DeviceStorage {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for DeviceStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceStorage")
            .field("is_open", &self.is_open())
            .finish()
    }
}

/// The console as a USB device.
///
/// Set the descriptors, add interfaces and endpoints, and then enable the device. Dropping this
/// disables it. The connection to the service closes with the last interface and endpoint.
#[derive(Debug)]
#[doc(alias = "DsClient")]
pub struct Device(Shared<Service>);

impl Device {
    /// Makes the device visible to the host.
    #[doc(alias = "EnableDevice")]
    pub fn enable(&self) -> Result {
        self.0.enable()
    }

    #[doc(alias = "DisableDevice")]
    pub fn disable(&self) -> Result {
        self.0.disable()
    }

    /// Returns the event for changes of [`Self::state`]. It has to be cleared.
    #[doc(alias = "GetStateChangeEvent")]
    pub fn state_change_event(&self) -> &KernelEvent {
        &self.0.state_change
    }

    #[doc(alias = "GetState")]
    pub fn state(&self) -> Result<State> {
        versioned!(self.0.client(), get_state | get_state_old())
    }

    /// Removes all descriptors.
    #[doc(alias = "ClearDeviceData")]
    pub fn clear_device_data(&self) -> Result {
        versioned!(self.0.client(), clear_device_data | clear_device_data_old())
    }

    /// Adds a string and returns its index for other descriptors.
    #[doc(alias = "AddUsbStringDescriptor")]
    pub fn add_string_descriptor(&self, descriptor: &StringDescriptor) -> Result<u8> {
        let descriptor = bytemuck::bytes_of(descriptor);
        versioned!(
            self.0.client(),
            add_usb_string_descriptor | add_usb_string_descriptor_old(descriptor)
        )
    }

    #[doc(alias = "DeleteUsbStringDescriptor")]
    pub fn delete_string_descriptor(&self, index: u8) -> Result {
        versioned!(
            self.0.client(),
            delete_usb_string_descriptor | delete_usb_string_descriptor_old(index)
        )
    }

    #[doc(alias = "SetUsbDeviceDescriptor")]
    pub fn set_device_descriptor(
        &self,
        descriptor: &DeviceDescriptor,
        speed: DeviceSpeed,
    ) -> Result {
        let descriptor = bytemuck::bytes_of(descriptor);
        versioned!(
            self.0.client(),
            set_usb_device_descriptor | set_usb_device_descriptor_old(descriptor, speed)
        )
    }

    #[doc(alias = "SetBinaryObjectStore")]
    pub fn set_binary_object_store(&self, store: &[u8]) -> Result {
        versioned!(
            self.0.client(),
            set_binary_object_store | set_binary_object_store_old(store)
        )
    }

    /// Adds an interface. The number must be below [`MAX_INTERFACES`].
    #[doc(alias = "AddInterface")]
    pub fn register_interface(&self, number: u8) -> Result<Interface> {
        let index = usize::from(number);
        if index >= MAX_INTERFACES {
            return Err(usb::INVALID_PARAMETER.error());
        }
        let service = &self.0;
        let object = versioned!(
            service.client(),
            register_interface | register_interface_old(number)
        )?;
        let id = expect(object)?.connection().id;
        let client = DsInterfaceClient::from(service.remote(id));
        let interface = Interface {
            setup: event(client.get_setup_event()?)?,
            control_in_completion: event(versioned!(
                client,
                get_ctrl_in_completion_event | get_ctrl_in_completion_event_old()
            )?)?,
            control_out_completion: event(versioned!(
                client,
                get_ctrl_out_completion_event | get_ctrl_out_completion_event_old()
            )?)?,
            control_in: Transfers::new(),
            control_out: Transfers::new(),
            service: service.clone(),
            id,
            number,
        };
        service.interfaces.lock()[index] = Some(id);
        Ok(interface)
    }
}

impl Drop for Device {
    #[doc(alias = "Finalize")]
    fn drop(&mut self) {
        // The service disables the device with the end of the session at the latest.
        let _ = self.0.disable();
    }
}

/// An interface of a [`Device`], with the endpoint for control transfers.
///
/// Disable the device before you drop its interfaces.
#[derive(Debug)]
#[doc(alias = "DsInterface")]
pub struct Interface {
    service: Shared<Service>,
    id: ObjectId,
    number: u8,
    setup: KernelEvent,
    control_in_completion: KernelEvent,
    control_out_completion: KernelEvent,
    control_in: Transfers,
    control_out: Transfers,
}

impl Interface {
    fn client(&self) -> DsInterfaceClient<Remote<'_>> {
        self.service.remote(self.id).into()
    }

    pub fn number(&self) -> u8 {
        self.number
    }

    /// Adds a descriptor to the configuration for a speed.
    #[doc(alias = "AppendConfigurationData")]
    pub fn append_configuration_data(&self, speed: DeviceSpeed, data: &[u8]) -> Result {
        match has_new_commands() {
            true => self.client().append_configuration_data(speed, data),
            false => self
                .client()
                .append_configuration_data_old(self.number, speed, data),
        }
    }

    /// Returns the event for a new [`Self::setup_packet`]. It has to be cleared.
    #[doc(alias = "GetSetupEvent")]
    pub fn setup_event(&self) -> &KernelEvent {
        &self.setup
    }

    /// Returns what the host asks for.
    #[doc(alias = "GetSetupPacket")]
    pub fn setup_packet(&self) -> Result<ControlRequest> {
        let mut packet = ControlRequest::zeroed();
        self.client()
            .get_setup_packet(bytemuck::bytes_of_mut(&mut packet))?;
        Ok(packet)
    }

    /// Enables only this interface, before 11.0.0. [`Device::enable`] does this too.
    #[doc(alias = "Enable")]
    pub fn enable(&self) -> Result {
        if self.service.is_enabled() || has_new_commands() {
            return Ok(());
        }
        self.client().enable_old()
    }

    /// Disables only this interface, before 11.0.0. [`Device::disable`] does this too.
    #[doc(alias = "Disable")]
    pub fn disable(&self) -> Result {
        if !self.service.is_enabled() || has_new_commands() {
            return Ok(());
        }
        self.client().disable_old()
    }

    /// Adds an endpoint while the device is disabled.
    ///
    /// The address has a number and a direction, see [`endpoint_address`](crate::endpoint_address).
    #[doc(alias = "AddEndpoint")]
    pub fn register_endpoint(&self, address: u8) -> Result<Endpoint> {
        if self.service.is_enabled() {
            return Err(usb::OPERATION_DENIED);
        }
        let id = expect(self.client().register_endpoint(address)?)?
            .connection()
            .id;
        let client = DsEndpointClient::from(self.service.remote(id));
        Ok(Endpoint {
            completion: event(client.get_completion_event()?)?,
            transfers: Transfers::new(),
            service: self.service.clone(),
            id,
            address,
        })
    }

    fn check_enabled(&self) -> Result {
        match self.service.is_enabled() {
            true => Ok(()),
            false => Err(usb::OPERATION_DENIED),
        }
    }

    #[doc(alias = "CtrlIn")]
    fn control_in(&self, buffer: &mut TransferBuffer, size: u32) -> Result<u32> {
        self.check_enabled()?;
        let client = self.client();
        self.control_in.run(
            buffer,
            size,
            |size, address| versioned!(client, ctrl_in_async | ctrl_in_async_old(size, address)),
            &self.control_in_completion,
            || {
                versioned!(
                    client,
                    get_ctrl_in_urb_report | get_ctrl_in_urb_report_old()
                )
            },
        )
    }

    #[doc(alias = "CtrlOut")]
    fn control_out(&self, buffer: &mut TransferBuffer, size: u32) -> Result<u32> {
        self.check_enabled()?;
        let client = self.client();
        self.control_out.run(
            buffer,
            size,
            |size, address| versioned!(client, ctrl_out_async | ctrl_out_async_old(size, address)),
            &self.control_out_completion,
            || {
                versioned!(
                    client,
                    get_ctrl_out_urb_report | get_ctrl_out_urb_report_old()
                )
            },
        )
    }

    fn stall_after_error<T>(&self, result: Result<T>) -> Result<T> {
        result.or_else(|error| {
            self.control_stall()?;
            Err(error)
        })
    }

    /// Receives the data of a control transfer, up to `size` bytes, and confirms it. Returns the
    /// number of bytes.
    ///
    /// Rejects the transfer if that fails.
    #[doc(alias = "CtrlRead")]
    pub fn control_read(&self, buffer: &mut TransferBuffer, size: u32) -> Result<u32> {
        let result = self.control_out(buffer, size).and_then(|transferred| {
            self.control_in(&mut TransferBuffer::empty(), 0)?;
            Ok(transferred)
        });
        self.stall_after_error(result)
    }

    /// Sends the first `size` bytes of a buffer in a control transfer and waits until the host
    /// confirms it. Returns the number of bytes.
    ///
    /// Rejects the transfer if that fails.
    #[doc(alias = "CtrlWrite")]
    pub fn control_write(&self, buffer: &mut TransferBuffer, size: u32) -> Result<u32> {
        let result = self.control_in(buffer, size).and_then(|transferred| {
            self.control_out(&mut TransferBuffer::empty(), 0)?;
            Ok(transferred)
        });
        self.stall_after_error(result)
    }

    /// Confirms a control transfer without data, or rejects it if that fails.
    #[doc(alias = "CtrlDone")]
    pub fn control_done(&self) -> Result {
        let result = self.control_in(&mut TransferBuffer::empty(), 0);
        self.stall_after_error(result.map(drop))
    }

    /// Rejects a control transfer.
    #[doc(alias = "CtrlStall")]
    pub fn control_stall(&self) -> Result {
        self.check_enabled()?;
        versioned!(self.client(), ctrl_stall | ctrl_stall_old())
    }
}

impl Drop for Interface {
    #[doc(alias = "DeleteInterface")]
    fn drop(&mut self) {
        self.service.interfaces.lock()[usize::from(self.number)] = None;
        self.service.close(self.id);
    }
}

/// How long a dropped endpoint waits for the next one of its cancelled transfers.
const CANCEL_TIMEOUT: TimeSpan = TimeSpan::from_secs(1);

/// An endpoint of an [`Interface`].
///
/// Dropping it cancels all transfers and waits for them. Memory of a transfer that does not end
/// within a second is lost.
#[derive(Debug)]
#[doc(alias = "DsEndpoint")]
pub struct Endpoint {
    service: Shared<Service>,
    id: ObjectId,
    address: u8,
    completion: KernelEvent,
    transfers: Transfers,
}

impl Endpoint {
    fn client(&self) -> DsEndpointClient<Remote<'_>> {
        self.service.remote(self.id).into()
    }

    pub fn address(&self) -> u8 {
        self.address
    }

    /// Transfers the first `size` bytes of a buffer, and returns how many bytes went over.
    ///
    /// Another thread can end the wait with [`Self::cancel`]. Only one thread at a time can use this
    /// or [`Self::report`]. Otherwise both can get [`usb::INTERNAL_STATE_ERROR`], and the endpoint
    /// keeps the memory of the buffer if the transfer still runs.
    ///
    /// # Errors
    ///
    /// - [`usb::INTERRUPTED`] if the transfer was cancelled.
    /// - [`usb::TRANSACTION_ERROR`] if it failed.
    #[doc(alias = "PostBuffer")]
    pub fn transfer(&self, buffer: &mut TransferBuffer, size: u32) -> Result<u32> {
        let client = self.client();
        self.transfers.run(
            buffer,
            size,
            |size, address| client.post_buffer_async(size, address),
            &self.completion,
            || client.get_urb_report(),
        )
    }

    /// Starts to transfer the first `size` bytes of a buffer, and returns the number of the
    /// transfer.
    ///
    /// The transfer takes the memory, and [`Self::take_buffer`] gives it back. The buffer keeps the
    /// memory if this fails.
    ///
    /// # Errors
    ///
    /// [`usb::RESOURCE_BUSY`] if the endpoint has the memory of
    /// [`RING_SIZE`](crate::RING_SIZE) other transfers.
    #[doc(alias = "PostBufferAsync")]
    pub fn start(&self, buffer: &mut TransferBuffer, size: u32) -> Result<u32> {
        self.transfers.start(buffer, size, |size, address| {
            self.client().post_buffer_async(size, address)
        })
    }

    /// Returns the event for the end of transfers. It has to be cleared.
    #[doc(alias = "GetCompletionEvent")]
    pub fn completion_event(&self) -> &KernelEvent {
        &self.completion
    }

    /// Returns the transfers that ended since the last report.
    #[doc(alias = "GetUrbReport")]
    pub fn report(&self) -> Result<Report> {
        self.transfers.report(|| self.client().get_urb_report())
    }

    /// Gives back the memory of a transfer, once a [`Self::report`] said that it is over.
    pub fn take_buffer(&self, id: u32) -> Option<TransferBuffer> {
        self.transfers.take(id)
    }

    /// Cancels all transfers. They are over when a report says so.
    #[doc(alias = "Cancel")]
    pub fn cancel(&self) -> Result {
        self.client().cancel()
    }

    /// Tells the host that the endpoint does not work any more.
    #[doc(alias = "Stall")]
    pub fn stall(&self) -> Result {
        self.client().stall()
    }

    /// Sets whether an empty packet follows a transfer that only has full packets.
    #[doc(alias = "SetZeroLengthTransfer")]
    pub fn set_zero_length_transfer(&self, is_enabled: bool) -> Result {
        self.client().set_zlt(is_enabled)
    }
}

impl Drop for Endpoint {
    #[doc(alias = "DeleteEndpoint")]
    fn drop(&mut self) {
        let _ = self.cancel();
        while self.transfers.is_running() {
            // The event can be clear although there is something to report.
            if self.report().is_err() {
                break;
            }
            if self.transfers.is_running() && !self.completion.wait_timeout(CANCEL_TIMEOUT) {
                break;
            }
            self.completion.clear();
        }
        self.service.close(self.id);
    }
}
