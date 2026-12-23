// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the MMU does with a table, for simulated processes.

use ams_kern_arch::user::simulated::{Access, Page};
use ams_kern_core::address::{PhysicalAddress, ProcessAddress};
use ams_kern_core::page_table::TableMemory;

use super::Table;
use super::update::Entries;

impl Table {
    /// Returns the physical address of a page, if the entry allows the access. Like
    /// the MMU, this does not wait for a change of the table.
    pub(super) fn simulated_address(
        &self,
        address: ProcessAddress,
        access: Access,
    ) -> Option<PhysicalAddress> {
        let entries = Entries::new(self.memory.linear(), self.process_space);
        let (cursor, block) = self.entries.find(&entries, address)?;
        let attributes = entries.read(cursor.entry()).attributes();
        let is_allowed = attributes.is_mapped()
            && match access {
                Access::Read => attributes.is_user_accessible(),
                Access::Write => attributes.is_user_accessible() && !attributes.is_read_only(),
                Access::PrivilegedRead => true,
            };
        block.address.filter(|_| is_allowed)
    }

    /// Returns the page at an address, if it is normal memory and the entry allows
    /// the access.
    pub fn simulated_page(&self, address: ProcessAddress, access: Access) -> Option<&'static Page> {
        let linear = self.memory.linear();
        let page = self.simulated_address(address, access)?;
        linear
            .contains(page, 1)
            .then(|| linear.simulated_page(page))
    }
}
