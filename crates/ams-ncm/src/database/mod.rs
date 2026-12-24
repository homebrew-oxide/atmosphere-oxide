// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Implementations of [`ContentMetaDatabase`](crate::ContentMetaDatabase).

mod integrated;
mod local;

pub use integrated::IntegratedContentMetaDatabase;
pub use local::{ContentMetaStore, LocalContentMetaDatabase};
