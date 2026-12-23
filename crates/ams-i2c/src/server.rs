// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The service that shares the devices of a [driver](crate::driver) with other programs.

use core::fmt;

use ams_dd::DeviceCode;
use ams_results::{ddsf, sf};
use ams_sf::{
    InAutoSelectBuffer, InBuffer, InPointerArray, Object, ObjectPool, OutAutoSelectBuffer,
    OutBuffer, Result, Transfer,
};

use crate::{CommandList, Device, DeviceName, IManager, ISession, TransactionOption};

/// The largest transaction, because its size has 12 bits.
const MAX_TRANSACTION_SIZE: usize = 0x1000;

/// The object of the service. The threads of the server need 0x2000 bytes of stack for it.
///
/// Commands that upstream does not have either fail with [`NOT_SUPPORTED`](sf::NOT_SUPPORTED).
#[doc(alias = "ManagerImpl")]
pub struct Manager<D: 'static, const N: usize> {
    open_device: fn(DeviceCode) -> Result<D>,
    sessions: &'static ObjectPool<ServedDevice<D>, N>,
}

impl<D, const N: usize> Manager<D, N> {
    /// `open_device` is usually [`Driver::open_device`](crate::driver::Driver::open_device) of a
    /// `static` driver. The pool has the devices that clients opened.
    pub const fn new(
        open_device: fn(DeviceCode) -> Result<D>,
        sessions: &'static ObjectPool<ServedDevice<D>, N>,
    ) -> Self {
        Self {
            open_device,
            sessions,
        }
    }
}

impl<D, const N: usize> fmt::Debug for Manager<D, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Manager").finish_non_exhaustive()
    }
}

impl<D: Device + Send + Sync, const N: usize> IManager for Manager<D, N> {
    fn open_session_for_dev(
        &self,
        _bus: i32,
        _address: u16,
        _addressing_mode: u32,
        _speed_mode: u32,
    ) -> Result<Object<dyn ISession>> {
        Err(sf::NOT_SUPPORTED)
    }

    fn open_session(&self, device: u32) -> Result<Object<dyn ISession>> {
        let name = DeviceName::from_raw(device).ok_or(ddsf::DEVICE_CODE_NOT_FOUND)?;
        self.open_session2(name.device_code().value())
    }

    fn has_device(&self, _device: u32) -> Result<bool> {
        Err(sf::NOT_SUPPORTED)
    }

    fn has_device_for_dev(&self, _device: u32) -> Result<bool> {
        Err(sf::NOT_SUPPORTED)
    }

    fn open_session2(&self, device_code: u32) -> Result<Object<dyn ISession>> {
        let device = (self.open_device)(DeviceCode::new(device_code))?;
        self.sessions
            .insert(ServedDevice(device))
            .ok_or(ddsf::OUT_OF_RESOURCE)
    }
}

/// A device that a client has open.
#[derive(Debug)]
#[doc(alias = "SessionImpl")]
pub struct ServedDevice<D>(D);

impl<D: Device> ServedDevice<D> {
    fn send_from<M: Transfer>(&self, data: InBuffer<'_, M>, option: u32) -> Result {
        let mut bytes = [0; MAX_TRANSACTION_SIZE];
        let bytes = bytes
            .get_mut(..data.len())
            .ok_or(sf::PRECONDITION_VIOLATION)?;
        data.copy_to(bytes);
        self.0
            .send(bytes, TransactionOption::from_bits_retain(option))
    }

    fn receive_to<M: Transfer>(&self, mut buffer: OutBuffer<'_, M>, option: u32) -> Result {
        let mut bytes = [0; MAX_TRANSACTION_SIZE];
        let bytes = bytes
            .get_mut(..buffer.len())
            .ok_or(sf::PRECONDITION_VIOLATION)?;
        self.0
            .receive(bytes, TransactionOption::from_bits_retain(option))?;
        buffer.copy_from(bytes);
        Ok(())
    }

    fn execute<M: Transfer>(
        &self,
        mut buffer: OutBuffer<'_, M>,
        commands: InPointerArray<'_, u8>,
    ) -> Result {
        let mut list = [0; CommandList::MAX_SIZE];
        let list = list
            .get_mut(..commands.len())
            .ok_or(sf::PRECONDITION_VIOLATION)?;
        commands.copy_to(list);
        let mut bytes = [0; MAX_TRANSACTION_SIZE];
        let bytes = bytes
            .get_mut(..buffer.len())
            .ok_or(sf::PRECONDITION_VIOLATION)?;
        self.0.execute_command_list(bytes, list)?;
        buffer.copy_from(bytes);
        Ok(())
    }
}

impl<D: Device + Send + Sync + 'static> ISession for ServedDevice<D> {
    fn send_old(&self, data: InBuffer<'_>, option: u32) -> Result {
        self.send_from(data, option)
    }

    fn receive_old(&self, buffer: OutBuffer<'_>, option: u32) -> Result {
        self.receive_to(buffer, option)
    }

    fn execute_command_list_old(
        &self,
        buffer: OutBuffer<'_>,
        commands: InPointerArray<'_, u8>,
    ) -> Result {
        self.execute(buffer, commands)
    }

    fn send(&self, data: InAutoSelectBuffer<'_>, option: u32) -> Result {
        self.send_from(data, option)
    }

    fn receive(&self, buffer: OutAutoSelectBuffer<'_>, option: u32) -> Result {
        self.receive_to(buffer, option)
    }

    fn execute_command_list(
        &self,
        buffer: OutAutoSelectBuffer<'_>,
        commands: InPointerArray<'_, u8>,
    ) -> Result {
        self.execute(buffer, commands)
    }

    fn set_retry_policy(&self, max_retry_count: i32, retry_interval_us: i32) -> Result {
        self.0.set_retry_policy(max_retry_count, retry_interval_us);
        Ok(())
    }
}
