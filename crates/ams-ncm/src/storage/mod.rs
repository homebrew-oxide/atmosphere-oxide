// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Implementations of [`ContentStorage`](crate::ContentStorage).

mod directory;
mod host;
mod integrated;
mod layout;
mod place_holder;
mod read_only;
mod writable;

pub use host::{HostContentStorage, RegisteredHostContent};
pub use integrated::IntegratedContentStorage;
pub use layout::{ContentLayout, PlaceHolderLayout};
pub use read_only::ReadOnlyContentStorage;
pub use writable::WritableContentStorage;

/// Implements functions of [`ContentStorage`](crate::ContentStorage) that a storage does not have.
macro_rules! refuse {
    ($error:expr; $($name:ident),+ $(,)?) => {
        $($crate::storage::refuse!(@$name $error);)+
    };
    (@generate_place_holder_id $error:expr) => {
        fn generate_place_holder_id(&self) -> Result<PlaceHolderId> {
            Err($error)
        }
    };
    (@create_place_holder $error:expr) => {
        fn create_place_holder(&self, _: PlaceHolderId, _: ContentId, _: i64) -> Result {
            Err($error)
        }
    };
    (@delete_place_holder $error:expr) => {
        fn delete_place_holder(&self, _: PlaceHolderId) -> Result {
            Err($error)
        }
    };
    (@has_place_holder $error:expr) => {
        fn has_place_holder(&self, _: PlaceHolderId) -> Result<bool> {
            Err($error)
        }
    };
    (@write_place_holder $error:expr) => {
        fn write_place_holder(&self, _: PlaceHolderId, _: i64, _: &[u8]) -> Result {
            Err($error)
        }
    };
    (@register $error:expr) => {
        fn register(&self, _: PlaceHolderId, _: ContentId) -> Result {
            Err($error)
        }
    };
    (@delete $error:expr) => {
        fn delete(&self, _: ContentId) -> Result {
            Err($error)
        }
    };
    (@place_holder_path $error:expr) => {
        fn place_holder_path(&self, _: PlaceHolderId) -> Result<Path> {
            Err($error)
        }
    };
    (@cleanup_all_place_holder $error:expr) => {
        fn cleanup_all_place_holder(&self) -> Result {
            Err($error)
        }
    };
    (@list_place_holder $error:expr) => {
        fn list_place_holder(&self, _: &mut [PlaceHolderId]) -> Result<usize> {
            Err($error)
        }
    };
    (@content_count $error:expr) => {
        fn content_count(&self) -> Result<i32> {
            Err($error)
        }
    };
    (@list_content_id $error:expr) => {
        fn list_content_id(&self, _: &mut [ContentId], _: i32) -> Result<usize> {
            Err($error)
        }
    };
    (@size_from_content_id $error:expr) => {
        fn size_from_content_id(&self, _: ContentId) -> Result<i64> {
            Err($error)
        }
    };
    (@revert_to_place_holder $error:expr) => {
        fn revert_to_place_holder(&self, _: PlaceHolderId, _: ContentId, _: ContentId) -> Result {
            Err($error)
        }
    };
    (@set_place_holder_size $error:expr) => {
        fn set_place_holder_size(&self, _: PlaceHolderId, _: i64) -> Result {
            Err($error)
        }
    };
    (@read_content_id_file $error:expr) => {
        fn read_content_id_file(&self, _: &mut [u8], _: ContentId, _: i64) -> Result {
            Err($error)
        }
    };
    (@rights_id_from_place_holder_id $error:expr) => {
        fn rights_id_from_place_holder_id(
            &self,
            _: PlaceHolderId,
            _: ContentAttributes,
        ) -> Result<RightsId> {
            Err($error)
        }
    };
    (@write_content_for_debug $error:expr) => {
        fn write_content_for_debug(&self, _: ContentId, _: i64, _: &[u8]) -> Result {
            Err($error)
        }
    };
    (@flush_place_holder $error:expr) => {
        fn flush_place_holder(&self) -> Result {
            Err($error)
        }
    };
    (@size_from_place_holder_id $error:expr) => {
        fn size_from_place_holder_id(&self, _: PlaceHolderId) -> Result<i64> {
            Err($error)
        }
    };
    (@repair_invalid_file_attribute $error:expr) => {
        fn repair_invalid_file_attribute(&self) -> Result {
            Err($error)
        }
    };
    (@rights_id_from_place_holder_id_with_cache $error:expr) => {
        fn rights_id_from_place_holder_id_with_cache(
            &self,
            _: PlaceHolderId,
            _: ContentId,
            _: ContentAttributes,
        ) -> Result<RightsId> {
            Err($error)
        }
    };
    (@register_path $error:expr) => {
        fn register_path(&self, _: ContentId, _: &Path) -> Result {
            Err($error)
        }
    };
    (@clear_registered_path $error:expr) => {
        fn clear_registered_path(&self) -> Result {
            Err($error)
        }
    };
}

pub(crate) use refuse;
