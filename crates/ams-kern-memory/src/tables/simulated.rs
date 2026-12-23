// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the MMU does with a table, for simulated processes.

use ams_kern_arch::user::simulated::{Access, Page};
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::page_table::TableMemory;

use super::Table;
use super::update::Entries;

impl Table {
    /// Returns the page at an address, if the entry allows the access. Like the
    /// MMU, this does not wait for a change of the table.
    pub fn simulated_page(&self, address: ProcessAddress, access: Access) -> Option<&'static Page> {
        let linear = self.memory.linear();
        let entries = Entries::new(linear, self.process_space);
        let (cursor, block) = self.entries.find(&entries, address)?;
        let attributes = entries.read(cursor.entry()).attributes();
        let is_allowed = attributes.is_mapped()
            && match access {
                Access::Read => attributes.is_user_accessible(),
                Access::Write => attributes.is_user_accessible() && !attributes.is_read_only(),
                Access::PrivilegedRead => true,
            };
        let page = block.address.filter(|_| is_allowed)?;
        linear
            .contains(page, 1)
            .then(|| linear.simulated_page(page))
    }
}
