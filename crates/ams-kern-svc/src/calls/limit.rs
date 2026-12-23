// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Resource limits.

use ams_kern::current;
use ams_kern::object::KernelObject;
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::slab::{KRef, Object};
use ams_kern_core::resource::{Accounts, Resource};
use ams_results::{Result, svc};
use ams_svc::{Handle, LimitableResource};

use super::object;

fn read(
    handle: Handle,
    which: LimitableResource,
    value: fn(&Accounts, Resource) -> i64,
) -> Result<i64> {
    let which = Resource::try_from(which)?;
    let limit: KRef<ResourceLimit> = object(handle)?;
    Ok(value(&limit.accounts(), which))
}

/// Returns how much of a resource can be in use.
#[doc(alias = "GetResourceLimitLimitValue")]
pub fn get_resource_limit_limit_value(
    out_value: &mut i64,
    handle: Handle,
    which: LimitableResource,
) -> Result {
    *out_value = read(handle, which, Accounts::limit)?;
    Ok(())
}

/// Returns how much of a resource is in use.
#[doc(alias = "GetResourceLimitCurrentValue")]
pub fn get_resource_limit_current_value(
    out_value: &mut i64,
    handle: Handle,
    which: LimitableResource,
) -> Result {
    *out_value = read(handle, which, Accounts::current)?;
    Ok(())
}

/// Returns how much of a resource was in use at most.
#[doc(alias = "GetResourceLimitPeakValue")]
pub fn get_resource_limit_peak_value(
    out_value: &mut i64,
    handle: Handle,
    which: LimitableResource,
) -> Result {
    *out_value = read(handle, which, Accounts::peak)?;
    Ok(())
}

/// Creates a limit that allows nothing.
#[doc(alias = "CreateResourceLimit")]
pub fn create_resource_limit(out_handle: &mut Handle) -> Result {
    let limit = ResourceLimit::slab()
        .allocate()
        .ok_or(svc::OUT_OF_RESOURCE)?;
    let object = KernelObject::ResourceLimit(limit.share());
    *out_handle = current::process().add_handle(object)?;
    Ok(())
}

/// Sets how much of a resource can be in use.
#[doc(alias = "SetResourceLimitLimitValue")]
pub fn set_resource_limit_limit_value(
    handle: Handle,
    which: LimitableResource,
    value: i64,
) -> Result {
    let which = Resource::try_from(which)?;
    let limit: KRef<ResourceLimit> = object(handle)?;
    limit.set_limit(which, value)
}
