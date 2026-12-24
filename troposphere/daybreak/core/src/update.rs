// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! `ams:su`, the service of Atmosphère that installs system updates from the SD card.

use bytemuck::{Pod, Zeroable};
use nx_services::async_ipc::AsyncResult;
use nx_services::client::{Bool, Fields};
use nx_services::ncm_types::{ContentId, ContentMetaKey};
use nx_services::ns::SystemUpdateProgress;
use nx_services::{Client, Text};
use nx_sf::{Buffer, Event, Kernel, Permission, Result, TransferMemory};

/// A path with its terminating zero.
type Path = Text<0x301>;

#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct UpdateInformation {
    pub version: u32,
    pub is_ex_fat_supported: Bool,
    reserved: [u8; 3],
    pub num_firmware_variations: u32,
    pub firmware_variation_ids: [u32; 16],
}

#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct UpdateValidationInfo {
    /// The result code of the contents that every console needs.
    pub result: u32,
    /// The result code of the contents for exFAT.
    pub ex_fat_result: u32,
    /// The first content that is missing or corrupt.
    pub invalid_key: ContentMetaKey,
    pub invalid_content_id: ContentId,
}

#[derive(Debug)]
pub struct UpdateService<K: Kernel> {
    client: Client<K>,
    /// Lent to the service until the session is closed, which is why it comes after the client.
    memory: Option<K::TransferMemory>,
}

impl<K: Kernel> UpdateService<K> {
    /// Wraps a session to `ams:su`.
    pub fn new(client: Client<K>) -> Self {
        Self {
            client,
            memory: None,
        }
    }

    pub fn update_information(&self, path: &str) -> Result<UpdateInformation> {
        self.client
            .request(0)
            .buffer(Buffer::pointer_in(&Path::new(path).0))
            .send_out()
    }

    /// Checks all contents of the update, which takes a while.
    pub fn validate_update(&self, path: &str) -> Result<UpdateValidationInfo> {
        self.client
            .request(1)
            .buffer(Buffer::pointer_in(&Path::new(path).0))
            .send_out()
    }

    /// Chooses the update to install and lends the service `size` bytes for the work.
    pub fn setup_update(&mut self, size: usize, path: &str, with_ex_fat: bool) -> Result<()> {
        let fields = Fields::new().with(u8::from(with_ex_fat));
        self.setup(2, fields, size, path)
    }

    /// Like [`setup_update`](Self::setup_update), with one of the
    /// [`firmware_variation_ids`](UpdateInformation::firmware_variation_ids).
    pub fn setup_update_with_variation(
        &mut self,
        size: usize,
        path: &str,
        with_ex_fat: bool,
        variation: u32,
    ) -> Result<()> {
        let fields = Fields::new().with(u8::from(with_ex_fat)).with(variation);
        self.setup(3, fields, size, path)
    }

    fn setup(&mut self, command: u32, fields: Fields, size: usize, path: &str) -> Result<()> {
        let kernel = self.client.transport();
        let memory = kernel.create_transfer_memory(size, Permission::NONE)?;
        self.client
            .request(command)
            .input_bytes(fields.with(memory.size() as u64).as_bytes())
            .handle(memory.handle())
            .buffer(Buffer::pointer_in(&Path::new(path).0))
            .send()?;
        self.memory = Some(memory);
        Ok(())
    }

    /// Starts to copy the update to the system partition.
    pub fn request_prepare_update(&self) -> Result<AsyncResult<K>> {
        let mut response = self.client.request(4).transact::<[u8; 0]>()?;
        let object = response.object()?;
        let event = Event::new(response.copy_handle()?, false);
        Ok(AsyncResult::new(self.client.child(object), event))
    }

    pub fn prepare_update_progress(&self) -> Result<SystemUpdateProgress> {
        self.client.request(5).send_out()
    }

    pub fn has_prepared_update(&self) -> Result<bool> {
        let is_prepared: Bool = self.client.request(6).send_out()?;
        Ok(is_prepared.get())
    }

    /// Installs the prepared update. The console has to restart afterwards.
    pub fn apply_prepared_update(&self) -> Result<()> {
        self.client.request(7).send()
    }
}
