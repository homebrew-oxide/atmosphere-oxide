// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What clients send and get, and limits.

use core::fmt;

use ams_ncm_types::open_enums;
use ams_sf::values;
use ams_time::PosixTime;
use ams_util::{KIB, Uuid};
use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};

use crate::{CategoryId, FieldId};

/// The memory that a [`ContextRecord`](crate::ContextRecord) usually has for strings and arrays.
#[doc(alias = "ArrayBufferSizeDefault")]
pub const DEFAULT_DATA_SIZE: usize = 0x100;
/// The most bytes that all strings and arrays of a category can have.
#[doc(alias = "ArrayBufferSizeMax")]
pub const MAX_DATA_SIZE: usize = 96 * KIB;
/// The most bytes that one string or array can have.
#[doc(alias = "ArrayFieldSizeMax")]
pub const MAX_ARRAY_SIZE: usize = 16 * KIB - 1;

#[doc(alias = "ReportCountMax")]
pub const MAX_REPORTS: usize = 50;
#[doc(alias = "AttachmentsPerReportMax")]
pub const MAX_ATTACHMENTS_PER_REPORT: usize = 5;
#[doc(alias = "AttachmentCountMax")]
pub const MAX_ATTACHMENTS: usize = MAX_REPORTS * MAX_ATTACHMENTS_PER_REPORT;
/// An attachment has to be smaller than this.
#[doc(alias = "AttachmentSizeMax")]
pub const ATTACHMENT_SIZE_LIMIT: usize = 512 * KIB;
/// The size of a name, with the zero at the end.
#[doc(alias = "AttachmentNameSizeMax")]
pub const ATTACHMENT_NAME_SIZE: usize = 0x20;

#[doc(alias = "FieldsPerContext")]
pub const MAX_FIELDS: usize = 20;
#[doc(alias = "CategoriesPerMultipleCategoryContext")]
pub const MAX_CATEGORIES_PER_MULTIPLE: usize = 0x10;
#[doc(alias = "FieldsPerMultipleCategoryContext")]
pub const MAX_FIELDS_PER_MULTIPLE: usize = MAX_CATEGORIES_PER_MULTIPLE * 4;

/// The size of an error code as text, with the zero at the end.
#[doc(alias = "ErrorCodeSizeMax")]
pub const ERROR_CODE_SIZE: usize = 15;
/// The size of a program ID as text, with the zero at the end.
#[doc(alias = "ProgramIdSizeMax")]
pub const PROGRAM_ID_SIZE: usize = 17;

open_enums! {
    /// Which values a field has.
    pub struct FieldType(u8) {
        U64 = 0,
        U32 = 1,
        I64 = 2,
        I32 = 3,
        STRING = 4,
        U8_ARRAY = 5,
        U32_ARRAY = 6,
        U64_ARRAY = 7,
        I32_ARRAY = 8,
        I64_ARRAY = 9,
        BOOL = 10,
        U16 = 11,
        U8 = 12,
        I16 = 13,
        I8 = 14,
        I8_ARRAY = 15,
    }

    /// Whether the user saw the error.
    pub struct ReportType(u32) {
        VISIBLE = 0,
        INVISIBLE = 1,
        /// Stands for all types in a filter.
        ANY = 2,
    }
}

impl FieldType {
    /// Returns whether the value of the field is an [`ArrayRange`].
    #[doc(alias = "IsArrayFieldType")]
    pub const fn is_array(self) -> bool {
        matches!(
            self,
            Self::STRING
                | Self::U8_ARRAY
                | Self::U32_ARRAY
                | Self::U64_ARRAY
                | Self::I8_ARRAY
                | Self::I32_ARRAY
                | Self::I64_ARRAY
        )
    }

    pub(crate) const fn is_known(self) -> bool {
        self.0 <= Self::I8_ARRAY.0
    }
}

impl ReportType {
    /// The number of types that reports can have.
    #[doc(alias = "ReportType_Count")]
    pub const COUNT: usize = 2;

    /// Returns the type as an index, unless it is only for filters.
    pub(crate) const fn index(self) -> Option<usize> {
        if self.0 < Self::COUNT as u32 {
            Some(self.0 as usize)
        } else {
            None
        }
    }
}

bitflags! {
    #[doc(alias("ReportFlag", "ReportFlagSet"))]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct ReportFlags: u32 {
        const TRANSMITTED = 1 << 0;
        const HAS_ATTACHMENT = 1 << 1;
        const _ = !0;
    }

    #[doc(alias("AttachmentFlag", "AttachmentFlagSet"))]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct AttachmentFlags: u32 {
        const HAS_OWNER = 1 << 1;
        const _ = !0;
    }

    #[doc(alias("CreateReportOptionFlag", "CreateReportOptionFlagSet"))]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct CreateReportOptions: u32 {
        /// Adds what the file system server knows about the storages.
        const SUBMIT_FS_INFO = 1 << 0;
        const _ = !0;
    }

    #[doc(alias("SubmitAttachmentOptionFlag", "SubmitAttachmentOptionFlagSet"))]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct SubmitAttachmentOptions: u32 {
        /// Asks for compression. The server ignores it.
        const LZ4_COMPRESSION = 1 << 0;
        const _ = !0;
    }
}

/// Identifies a report or an attachment. Only the UUID at the start counts.
macro_rules! identifiers {
    ($($(#[$meta:meta])* pub struct $name:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Default, Eq, Pod, Zeroable)]
        #[repr(C)]
        pub struct $name {
            uuid: [u8; 16],
            unused: [u8; 4],
        }

        impl $name {
            pub const fn new(uuid: Uuid) -> Self {
                Self { uuid: uuid.0, unused: [0; 4] }
            }

            pub const fn uuid(&self) -> Uuid {
                Uuid(self.uuid)
            }
        }

        impl PartialEq for $name {
            fn eq(&self, other: &Self) -> bool {
                self.uuid == other.uuid
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.uuid())
            }
        }

        const _: () = assert!(size_of::<$name>() == 20);
    )+};
}

identifiers! {
    /// The ID of a report. Only the UUID in it counts.
    pub struct ReportId;
    /// The ID of an attachment. Only the UUID in it counts.
    pub struct AttachmentId;
}

/// What the creator of a report wants to remember about it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(transparent)]
pub struct ReportMetaData(pub [u8; 0x20]);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ReportInfo {
    pub report_type: ReportType,
    pub id: ReportId,
    pub meta_data: ReportMetaData,
    pub flags: ReportFlags,
    padding: u32,
    pub timestamp_user: PosixTime,
    pub timestamp_network: PosixTime,
    /// The size of the file in bytes.
    pub report_size: i64,
    reserved: [u64; 3],
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct ReportList {
    pub report_count: u32,
    padding: u32,
    pub reports: [ReportInfo; MAX_REPORTS],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct AttachmentInfo {
    pub owner_report_id: ReportId,
    pub attachment_id: AttachmentId,
    pub flags: AttachmentFlags,
    padding: u32,
    /// The size of the file in bytes.
    pub attachment_size: i64,
    /// The name, with zeros after it.
    pub attachment_name: [u8; ATTACHMENT_NAME_SIZE],
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct AttachmentList {
    pub attachment_count: u32,
    padding: u32,
    pub attachments: [AttachmentInfo; MAX_ATTACHMENTS_PER_REPORT],
}

/// Where a string or an array is in the data next to the fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ArrayRange {
    #[doc(alias = "start_idx")]
    pub start: u32,
    /// The number of bytes.
    pub size: u32,
}

/// A field with its value.
#[derive(Clone, Copy, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FieldEntry {
    pub id: FieldId,
    pub field_type: FieldType,
    padding: [u8; 3],
    /// The value in little endian or an [`ArrayRange`].
    value: [u8; 8],
}

impl FieldEntry {
    /// Makes a field without checking whether this is the right type for it.
    pub const fn new(id: FieldId, value: FieldValue) -> Self {
        let (field_type, value) = match value {
            FieldValue::Bool(value) => (FieldType::BOOL, value as u64),
            FieldValue::U8(value) => (FieldType::U8, value as u64),
            FieldValue::U16(value) => (FieldType::U16, value as u64),
            FieldValue::U32(value) => (FieldType::U32, value as u64),
            FieldValue::U64(value) => (FieldType::U64, value),
            FieldValue::I8(value) => (FieldType::I8, value as u8 as u64),
            FieldValue::I16(value) => (FieldType::I16, value as u16 as u64),
            FieldValue::I32(value) => (FieldType::I32, value as u32 as u64),
            FieldValue::I64(value) => (FieldType::I64, value as u64),
        };
        Self {
            id,
            field_type,
            padding: [0; 3],
            value: value.to_le_bytes(),
        }
    }

    /// Makes a field with a string or an array.
    pub fn with_array(id: FieldId, field_type: FieldType, range: ArrayRange) -> Self {
        Self {
            id,
            field_type,
            padding: [0; 3],
            value: bytemuck::cast(range),
        }
    }

    /// Returns the value, unless it is a string, an array or of an unknown type.
    pub const fn value(&self) -> Option<FieldValue> {
        let value = u64::from_le_bytes(self.value);
        Some(match self.field_type {
            FieldType::BOOL => FieldValue::Bool(value as u8 != 0),
            FieldType::U8 => FieldValue::U8(value as u8),
            FieldType::U16 => FieldValue::U16(value as u16),
            FieldType::U32 => FieldValue::U32(value as u32),
            FieldType::U64 => FieldValue::U64(value),
            FieldType::I8 => FieldValue::I8(value as i8),
            FieldType::I16 => FieldValue::I16(value as i16),
            FieldType::I32 => FieldValue::I32(value as i32),
            FieldType::I64 => FieldValue::I64(value as i64),
            _ => return None,
        })
    }

    /// Returns where the string or the array of this field is.
    pub fn array_range(&self) -> Option<ArrayRange> {
        self.field_type
            .is_array()
            .then(|| bytemuck::cast(self.value))
    }

    /// Returns whether this is a flag that is set.
    pub(crate) fn is_true(&self) -> bool {
        self.value() == Some(FieldValue::Bool(true))
    }
}

impl fmt::Debug for FieldEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("FieldEntry");
        debug.field("id", &self.id);
        match (self.value(), self.array_range()) {
            (Some(value), _) => debug.field("value", &value),
            (None, range) => debug
                .field("field_type", &self.field_type)
                .field("range", &range),
        };
        debug.finish()
    }
}

/// The value of a field that is not an array.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldValue {
    Bool(bool),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
}

macro_rules! field_values {
    ($($variant:ident($type:ty),)+) => {$(
        impl From<$type> for FieldValue {
            fn from(value: $type) -> Self {
                Self::$variant(value)
            }
        }
    )+};
}

field_values! {
    Bool(bool),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
}

/// How many fields and bytes of data a category has in a list of several.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct CategoryEntry {
    pub category: CategoryId,
    pub field_count: u32,
    #[doc(alias = "array_buffer_count")]
    pub data_size: u32,
}

/// The fields of a category.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct ContextEntry {
    pub version: u32,
    pub field_count: u32,
    pub category: CategoryId,
    padding: u32,
    pub fields: [FieldEntry; MAX_FIELDS],
    /// Only for the memory of the client.
    #[doc(alias = "array_buffer")]
    data_pointer: u64,
    #[doc(alias = "array_free_count")]
    data_free_size: u32,
    #[doc(alias = "array_buffer_size")]
    data_size: u32,
}

impl ContextEntry {
    /// Returns an entry without fields.
    pub const fn new(category: CategoryId) -> Self {
        const EMPTY: FieldEntry = FieldEntry {
            id: FieldId(0),
            field_type: FieldType(0),
            padding: [0; 3],
            value: [0; 8],
        };
        Self {
            version: 0,
            field_count: 0,
            category,
            padding: 0,
            fields: [EMPTY; MAX_FIELDS],
            data_pointer: 0,
            data_free_size: 0,
            data_size: 0,
        }
    }
}

/// The fields of several categories.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct MultipleCategoryContextEntry {
    pub version: u32,
    pub category_count: u32,
    pub categories: [CategoryId; MAX_CATEGORIES_PER_MULTIPLE],
    pub field_counts: [u32; MAX_CATEGORIES_PER_MULTIPLE],
    #[doc(alias = "array_buf_counts")]
    pub data_sizes: [u32; MAX_CATEGORIES_PER_MULTIPLE],
    pub fields: [FieldEntry; MAX_FIELDS_PER_MULTIPLE],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct StorageUsageStatistics {
    pub journal_uuid: [u8; 16],
    pub used_storage_size: u32,
    padding: u32,
    pub max_report_size: i64,
    /// The number of reports by [`ReportType`].
    pub report_count: [u32; ReportType::COUNT],
    /// How many reports were deleted for new ones after someone transmitted them.
    pub transmitted_count: [u32; ReportType::COUNT],
    /// How many reports were deleted for new ones before that.
    pub untransmitted_count: [u32; ReportType::COUNT],
}

/// An error that the system may tell the user about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NotifiableErrorCodeReportEntry {
    pub error_code: [u8; ERROR_CODE_SIZE],
    pub program_id: [u8; PROGRAM_ID_SIZE],
    pub is_visible: u8,
    pub is_system_abort: u8,
    pub is_application_abort: u8,
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct NotifiableErrorCodesData {
    pub entry_count: u32,
    pub entries: [NotifiableErrorCodeReportEntry; 50],
    pub firmware_display_version: [u8; 0x18],
    pub private_os_version: [u8; 96],
    pub product_model: [u8; 16],
    pub region_code: [u8; 34],
}

const _: () = {
    assert!(size_of::<ReportInfo>() == 0x70);
    assert!(size_of::<ReportList>() == 0x15E8);
    assert!(size_of::<AttachmentInfo>() == 0x58);
    assert!(size_of::<AttachmentList>() == 0x1C0);
    assert!(size_of::<FieldEntry>() == 0x10);
    assert!(size_of::<CategoryEntry>() == 0xC);
    assert!(size_of::<ContextEntry>() == 0x160);
    assert!(size_of::<MultipleCategoryContextEntry>() == 0x4C8);
    assert!(size_of::<StorageUsageStatistics>() == 0x38);
    assert!(size_of::<NotifiableErrorCodeReportEntry>() == 0x23);
    assert!(size_of::<NotifiableErrorCodesData>() == 0x784);
};

values!(
    ReportFlags,
    AttachmentFlags,
    CreateReportOptions,
    SubmitAttachmentOptions,
    ReportId,
    AttachmentId,
    StorageUsageStatistics
);
