// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Names with which processes find ports without a handle.

use ams_kern_base::mutex::LightMutex;
use ams_kern_base::slab::KRef;
use ams_results::{Result, svc};

use crate::port::ClientPort;

/// A name, with zeros behind it.
#[doc(alias = "NameLengthMax")]
pub type Name = [u8; 12];

/// The number of names that can exist.
#[doc(alias = "SlabCountKObjectName")]
const NUM_NAMES: usize = 7;

type Entry = Option<(Name, KRef<ClientPort>)>;

static NAMES: LightMutex<[Entry; NUM_NAMES]> = LightMutex::new([const { None }; NUM_NAMES]);

/// Gives a port a name that no other port has.
#[doc(alias = "KObjectName::NewFromName")]
pub fn add(name: &Name, port: &KRef<ClientPort>) -> Result {
    let mut names = NAMES.lock();
    let free = (names.iter().position(Option::is_none)).ok_or(svc::OUT_OF_RESOURCE)?;
    if names.iter().flatten().any(|(other, _)| other == name) {
        return Err(svc::INVALID_STATE);
    }
    names[free] = Some((*name, port.clone()));
    Ok(())
}

/// Finds the port with a name.
#[doc(alias = "KObjectName::Find")]
pub fn find(name: &Name) -> Option<KRef<ClientPort>> {
    let names = NAMES.lock();
    let (_, port) = names.iter().flatten().find(|(other, _)| other == name)?;
    Some(port.clone())
}

/// Removes a name. This is only possible when the server has closed the port.
#[doc(alias = "KObjectName::Delete")]
pub fn remove(name: &Name) -> Result {
    let mut names = NAMES.lock();
    let entry = names
        .iter_mut()
        .find(|entry| entry.as_ref().is_some_and(|(other, _)| other == name))
        .ok_or(svc::NOT_FOUND)?;
    if (entry.as_ref()).is_some_and(|(_, port)| !port.parent().is_server_closed()) {
        return Err(svc::INVALID_STATE);
    }
    *entry = None;
    Ok(())
}
