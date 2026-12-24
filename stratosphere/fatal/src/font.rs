// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::mem::ManuallyDrop;

use nx_services::ServiceManager;
use nx_services::pl::{ServiceType, SharedFonts};
use nx_sf::{Kernel, Result};

const SERVICE: &str = "pl:u";

/// Opens the service that has the fonts of the system, without a session of the service manager.
///
/// Since 16.0.0 there are not enough sessions of `pl:u` for all programs that want one. The clone of
/// a session does not count.
#[doc(alias = "InitializePlatformServiceWithoutSessionCountForHomebrewCompatibility")]
pub fn open_fonts<K: Kernel>(services: &mut ServiceManager<K>) -> Result<SharedFonts<K>> {
    // SAFETY: Only the client below uses the session, and it knows the commands of the service.
    let clone = unsafe { services.service(SERVICE) }?.try_clone()?;
    let clone = ManuallyDrop::new(clone);
    // SAFETY: The session leads to the service, and it stays open until the program ends.
    unsafe { services.add_override(SERVICE, clone.session()) }?;
    SharedFonts::open(services, ServiceType::USER)
}
