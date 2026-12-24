// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The service `htc:tenv`, which has variables for programs that a development computer starts.
//!
//! The commands for the variables do not exist upstream either. They fail with
//! [`NOT_SUPPORTED`](sf::NOT_SUPPORTED) here, while upstream ends the program.

#![no_std]
#![forbid(unsafe_code)]

use ams_results::{os, sf};
use ams_sf::{ClientProcessId, Object, ObjectPool, OutBuffer, Result, interface, values};
use ams_sm::ServiceName;
use bytemuck::{Pod, Zeroable};

pub const SERVICE_NAME: ServiceName = ServiceName::new("htc:tenv");

/// The name of a variable. Zeros fill the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(transparent)]
pub struct VariableName(pub [u8; 0x40]);

values!(VariableName);

interface! {
    /// The variables of a program.
    pub trait IService(0x041F_65C5) => ServiceClient {
        [0] fn get_variable(&self, out_buffer: OutBuffer<'_>, name: VariableName) -> Result<i64>;
        [1] fn get_variable_length(&self, name: VariableName) -> Result<i64>;
        [2] fn wait_until_variable_available(&self, timeout_ms: i64) -> Result;
    }
}

interface! {
    /// The object of the service.
    pub trait IServiceManager(0x3864_9D88) => ServiceManagerClient {
        [0] fn get_service_interface(&self, process_id: ClientProcessId)
            -> Result<Object<dyn IService>>;
    }
}

/// The variables of a program, for which there are no commands yet.
#[derive(Debug)]
pub struct Service(());

impl IService for Service {
    fn get_variable(&self, _: OutBuffer<'_>, _: VariableName) -> Result<i64> {
        Err(sf::NOT_SUPPORTED)
    }

    fn get_variable_length(&self, _: VariableName) -> Result<i64> {
        Err(sf::NOT_SUPPORTED)
    }

    fn wait_until_variable_available(&self, _: i64) -> Result {
        Err(sf::NOT_SUPPORTED)
    }
}

/// The object of the service, for up to `N` clients.
#[derive(Debug)]
pub struct ServiceManager<const N: usize> {
    objects: &'static ObjectPool<Service, N>,
}

impl<const N: usize> ServiceManager<N> {
    pub const fn new(objects: &'static ObjectPool<Service, N>) -> Self {
        Self { objects }
    }
}

impl<const N: usize> IServiceManager for ServiceManager<N> {
    /// # Errors
    ///
    /// [`OUT_OF_MEMORY`](os::OUT_OF_MEMORY) if there are too many clients.
    fn get_service_interface(&self, _: ClientProcessId) -> Result<Object<dyn IService>> {
        self.objects.insert(Service(())).ok_or(os::OUT_OF_MEMORY)
    }
}
