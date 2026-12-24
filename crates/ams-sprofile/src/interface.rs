// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The commands of the services `sprof:bg` and `sprof:sp`.

use ams_sf::{InBuffer, Object, OutArray, OutBuffer, OutCopyHandle, Pointer, Result, interface};

use crate::types::{HashKey, ProfileUrl, ValueType};

interface! {
    /// The first object of both services since 14.0.0.
    pub trait IServiceGetter(0x2CFB_8417) => ServiceGetterClient {
        [0] fn get_service_for_system_process(&self)
            -> Result<Object<dyn ISprofileServiceForSystemProcess>>;
        [1] fn get_service_for_bg_agent(&self) -> Result<Object<dyn ISprofileServiceForBgAgent>>;
    }
}

interface! {
    /// The service `sprof:bg`, for the program that downloads profiles.
    ///
    /// The metadata in its commands is a [`MetadataPayload`](crate::MetadataPayload).
    pub trait ISprofileServiceForBgAgent(0xCCD8_28EC) => SprofileServiceForBgAgentClient {
        [100] fn open_profile_importer(&self) -> Result<Object<dyn IProfileImporter>>;
        /// Returns the addresses of all profiles that are new in the metadata, and their number.
        #[doc(alias = "GetProfileDownloadUrlList")]
        [200, V13_0_0..=V22_5_0] fn profile_download_url_list(
            &self,
            urls: OutArray<'_, ProfileUrl>,
            metadata: InBuffer<'_>,
        ) -> Result<u32>;
        /// Returns whether the server has no metadata, or other metadata than this.
        #[doc(alias = "GetMetadataNewness")]
        [201, V13_0_0..=V22_5_0] fn metadata_newness(&self, revision_key: HashKey) -> Result<bool>;
        [2000] fn clear_save_data_for_test(&self) -> Result;
    }
}

interface! {
    /// Replaces the profiles. Only a commit changes anything for the readers.
    pub trait IProfileImporter(0x1629_C4E6) => ProfileImporterClient {
        /// Imports a [`ProfilePayload`](crate::ProfilePayload).
        [0] fn import_profile(&self, profile: InBuffer<'_>) -> Result;
        [1, V13_0_0..=V22_5_0] fn commit(&self) -> Result;
        /// Imports a [`MetadataPayload`](crate::MetadataPayload). This has to come first.
        [2, V13_0_0..=V22_5_0] fn import_metadata(&self, metadata: InBuffer<'_>) -> Result;
    }
}

interface! {
    /// The service `sprof:sp`, for programs that use profiles.
    pub trait ISprofileServiceForSystemProcess(0x9196_12FB)
        => SprofileServiceForSystemProcessClient {
        [100] fn open_profile_reader(&self) -> Result<Object<dyn IProfileReader>>;
        [101] fn open_profile_update_observer(&self) -> Result<Object<dyn IProfileUpdateObserver>>;
        /// Only works in the debug mode.
        [900] fn open_profile_controller_for_debug(&self)
            -> Result<Object<dyn IProfileControllerForDebug>>;
    }
}

interface! {
    /// Reads values. The arrays that exist since 23.0.0 are always empty.
    pub trait IProfileReader(0x9709_0D4D) => ProfileReaderClient {
        #[doc(alias = "GetInt64Value")]
        [0] fn int64_value(&self, profile: HashKey, key: HashKey) -> Result<i64>;
        #[doc(alias = "GetUInt64Value")]
        [1] fn uint64_value(&self, profile: HashKey, key: HashKey) -> Result<u64>;
        #[doc(alias = "GetInt32Value")]
        [2] fn int32_value(&self, profile: HashKey, key: HashKey) -> Result<i32>;
        #[doc(alias = "GetUInt32Value")]
        [3] fn uint32_value(&self, profile: HashKey, key: HashKey) -> Result<u32>;
        #[doc(alias = "GetBooleanValue")]
        [4] fn boolean_value(&self, profile: HashKey, key: HashKey) -> Result<u8>;
        #[doc(alias = "GetAnyValue")]
        [5, V23_0_0..] fn any_value(&self, profile: HashKey, key: HashKey) -> Result<u64>;
        #[doc(alias = "GetInt8ValueArray")]
        [6, V23_0_0..] fn int8_value_array(
            &self,
            values: OutBuffer<'_>,
            profile: HashKey,
            key: HashKey,
        ) -> Result<u32>;
        #[doc(alias = "GetInt64ValueArray")]
        [7, V23_0_0..] fn int64_value_array(
            &self,
            values: OutBuffer<'_, Pointer>,
            profile: HashKey,
            key: HashKey,
        ) -> Result<u32>;
        #[doc(alias = "GetUInt64ValueArray")]
        [8, V23_0_0..] fn uint64_value_array(
            &self,
            values: OutBuffer<'_, Pointer>,
            profile: HashKey,
            key: HashKey,
        ) -> Result<u32>;
        #[doc(alias = "GetInt32ValueArray")]
        [9, V23_0_0..] fn int32_value_array(
            &self,
            values: OutBuffer<'_, Pointer>,
            profile: HashKey,
            key: HashKey,
        ) -> Result<u32>;
        #[doc(alias = "GetUInt32ValueArray")]
        [10, V23_0_0..] fn uint32_value_array(
            &self,
            values: OutBuffer<'_, Pointer>,
            profile: HashKey,
            key: HashKey,
        ) -> Result<u32>;
        #[doc(alias = "GetUInt8ValueArray")]
        [11, V23_0_0..] fn uint8_value_array(
            &self,
            values: OutBuffer<'_, Pointer>,
            profile: HashKey,
            key: HashKey,
        ) -> Result<u32>;
        #[doc(alias = "GetAnyValueArray")]
        [12, V23_0_0..] fn any_value_array(
            &self,
            values: OutBuffer<'_, Pointer>,
            profile: HashKey,
            key: HashKey,
        ) -> Result<u32>;
    }
}

interface! {
    /// Tells a program when its profiles change.
    pub trait IProfileUpdateObserver(0xB52A_765C) => ProfileUpdateObserverClient {
        [0] fn subscribe(&self, profile: HashKey) -> Result;
        [1] fn unsubscribe(&self, profile: HashKey) -> Result;
        #[doc(alias = "GetUpdateEventNativeHandle")]
        [2] fn update_event(&self) -> Result<OutCopyHandle>;
    }
}

interface! {
    pub trait IProfileControllerForDebug(0xA8C1_4F64) => ProfileControllerForDebugClient {
        [2000] fn clear_save_data(&self) -> Result;
        /// Returns a value of any type.
        [2001] fn query_value(&self, profile: HashKey, key: HashKey) -> Result<(ValueType, u64)>;
        [2002, V23_0_0..] fn query_value_array(
            &self,
            values: OutBuffer<'_>,
            profile: HashKey,
            key: HashKey,
        ) -> Result<(ValueType, u32)>;
    }
}
