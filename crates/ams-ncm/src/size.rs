// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How much space contents need.

use ams_ncm_types::ContentMetaKey;
use ams_results::Result;

use crate::{ContentInfo, ContentMetaDatabase};

/// The largest cluster of a storage.
pub const MAX_CLUSTER_SIZE: i64 = 256 << 10;

const ENCRYPTION_METADATA_SIZE: i64 = 16 << 10;
const CONCATENATION_FILE_SIZE_MAX: i64 = 4 << 30;

/// Returns the space that a new content with this size needs at most.
pub const fn calculate_required_size(file_size: i64, cluster_size: i64) -> i64 {
    calculate_required_size_for_extension(file_size, cluster_size)
        + ENCRYPTION_METADATA_SIZE
        + cluster_size * 3
}

/// Returns the space that a content needs that grows to this size.
pub const fn calculate_required_size_for_extension(file_size: i64, cluster_size: i64) -> i64 {
    file_size + (file_size / CONCATENATION_FILE_SIZE_MAX + 1) * cluster_size
}

/// Returns the space that the contents of a content meta need at most.
pub fn estimate_required_size(
    key: ContentMetaKey,
    database: &dyn ContentMetaDatabase,
) -> Result<i64> {
    let mut infos = [ContentInfo::default(); 0x10];
    let mut size = 0;
    let mut offset = 0;
    loop {
        let count = database.list_content_info(&mut infos, key, offset)?;
        size += infos[..count]
            .iter()
            .map(|info| calculate_required_size(info.size() as i64, MAX_CLUSTER_SIZE))
            .sum::<i64>();
        if count != infos.len() {
            return Ok(size);
        }
        offset += count as i32;
    }
}
