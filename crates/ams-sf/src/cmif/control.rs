// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Commands about a session itself, which every server has.

use ams_results::{Result, sf};

use super::domain::DomainId;
use super::server::{Host, Target};
use crate::handle::OutMoveHandle;
use crate::layout::{ArgumentKind, Layout, OutputKind};

#[doc(alias = "IHipcManager")]
pub const INTERFACE_ID: u32 = 0xEC6B_E3FF;

pub const CONVERT_CURRENT_OBJECT_TO_DOMAIN: u32 = 0;
pub const COPY_FROM_CURRENT_DOMAIN: u32 = 1;
pub const CLONE_CURRENT_OBJECT: u32 = 2;
pub const QUERY_POINTER_BUFFER_SIZE: u32 = 3;
pub const CLONE_CURRENT_OBJECT_EX: u32 = 4;

const WORD: ArgumentKind = ArgumentKind::Value { size: 4, align: 4 };

pub static VALUE_16: Layout = Layout::cmif(&[], &[OutputKind::Value { size: 2, align: 2 }]);
pub static VALUE_32: Layout = Layout::cmif(&[], &[OutputKind::Value { size: 4, align: 4 }]);
pub static MOVE_HANDLE: Layout = Layout::cmif(&[], &[OutputKind::MoveHandle]);
/// Like [`MOVE_HANDLE`], with a number as argument.
pub static MOVE_HANDLE_BY_ID: Layout = Layout::cmif(&[WORD], &[OutputKind::MoveHandle]);

/// Replaces the object of a session with a domain that has the object.
///
/// Upstream also puts a domain into another one, which no client can use. Here it is an error.
pub fn convert(host: &dyn Host, target: &mut Target) -> Result<u32> {
    let Target::Object(object) = target else {
        return Err(sf::NOT_SUPPORTED);
    };
    let domain = host.create_domain().ok_or(sf::hipc::OUT_OF_DOMAINS)?;
    let mut ids = [0];
    if let Err(error) = host.insert_objects(domain, &mut [Some(object.clone())], &mut ids) {
        host.release_domain(domain);
        return Err(error);
    }
    *target = Target::Domain(domain);
    Ok(ids[0])
}

/// Creates a session for one object of a domain.
pub fn copy(host: &dyn Host, target: &Target, id: u32) -> Result<OutMoveHandle> {
    let Target::Domain(domain) = target else {
        return Err(sf::hipc::TARGET_NOT_DOMAIN);
    };
    let object = host
        .domain_object(*domain, id)
        .ok_or(sf::hipc::DOMAIN_OBJECT_NOT_FOUND)?;
    host.open_session(Target::Object(object)).map(Into::into)
}

/// Creates another session for the same object or domain.
pub fn clone(host: &dyn Host, target: &Target) -> Result<OutMoveHandle> {
    let target = match target {
        Target::Object(object) => Target::Object(object.clone()),
        &Target::Domain(domain) => Target::Domain(share(host, domain)),
    };
    host.open_session(target).map(Into::into)
}

fn share(host: &dyn Host, domain: DomainId) -> DomainId {
    host.retain_domain(domain);
    domain
}
