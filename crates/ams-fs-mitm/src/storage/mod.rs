// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Partitions of the built-in storage that clients cannot damage.

mod boot0;
mod calibration;
mod sectored;

pub use boot0::{
    Boot0Storage, CustomPublicKeyBoot0Storage, PUBLIC_KEY_SIZE, has_custom_public_key,
};
pub use calibration::{CALIBRATION_DATA, CalibrationBinaryStorage, FakeCalibration, SECURE_BACKUP};

/// Implements the methods of a storage that the field `base` has as well.
macro_rules! forward_storage_methods {
    () => {
        fn flush(&self) -> ams_results::Result {
            self.base.0.flush()
        }

        fn set_size(&self, size: i64) -> ams_results::Result {
            self.base.0.set_size(size)
        }

        fn size(&self) -> ams_results::Result<i64> {
            self.base.0.size()
        }

        fn operate_range(
            &self,
            output: &mut [u8],
            operation: ams_fs::OperationId,
            offset: i64,
            size: i64,
            input: &[u8],
        ) -> ams_results::Result {
            self.base
                .0
                .operate_range(output, operation, offset, size, input)
        }

        fn object_id(&self) -> Option<ams_sf::ObjectId> {
            self.base.0.object_id()
        }
    };
}
use forward_storage_methods;
