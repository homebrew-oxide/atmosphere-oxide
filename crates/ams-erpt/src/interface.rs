// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The commands of the services `erpt:c` and `erpt:r`.

use ams_ncm_types::{ApplicationId, ProgramId};
use ams_sf::{
    AutoSelect, InArray, InBuffer, InStruct, MapAlias, Object, OutBuffer, OutCopyHandle, OutStruct,
    Result, interface,
};
use ams_time::SteadyClockTimePoint;

use crate::{
    AttachmentFlags, AttachmentId, CategoryEntry, CreateReportOptions, FieldEntry,
    MultipleCategoryContextEntry, NotifiableErrorCodesData, ReportFlags, ReportId, ReportType,
    StorageUsageStatistics, SubmitAttachmentOptions,
};

interface! {
    /// The service `erpt:c` for programs that report errors.
    ///
    /// Buffers named `context` have a [`ContextEntry`](crate::ContextEntry), and `data` has its
    /// strings and arrays. `meta_data` is empty or has a [`ReportMetaData`](crate::ReportMetaData).
    /// `result` is the raw code of the error, or zero.
    pub trait IContext(0xDD41_DD03) => ContextClient {
        [0] fn submit_context(&self, context: InBuffer<'_>, data: InBuffer<'_>) -> Result;
        [1] fn create_report_v0(
            &self,
            report_type: ReportType,
            context: InBuffer<'_>,
            data: InBuffer<'_>,
            meta_data: InBuffer<'_>,
        ) -> Result;
        [2, V3_0_0..] fn set_initial_launch_settings_completion_time(
            &self,
            time_point: SteadyClockTimePoint,
        ) -> Result;
        [3, V3_0_0..] fn clear_initial_launch_settings_completion_time(&self) -> Result;
        [4, V3_0_0..] fn update_power_on_time(&self) -> Result;
        [5, V3_0_0..=V12_0_0] fn update_awake_time(&self) -> Result;
        [5, V21_0_0..] fn create_report_with_additional_context(
            &self,
            report_type: ReportType,
            context: InBuffer<'_>,
            data: InBuffer<'_>,
            meta_data: InBuffer<'_>,
            result: u32,
            options: CreateReportOptions,
            categories: InArray<'_, CategoryEntry>,
            fields: InArray<'_, FieldEntry>,
            additional_data: InBuffer<'_>,
        ) -> Result;
        [6, V5_0_0..=V12_0_0] fn submit_multiple_category_context(
            &self,
            context: InStruct<'_, MultipleCategoryContextEntry, MapAlias>,
            data: InBuffer<'_>,
        ) -> Result;
        [6, V21_0_0..] fn submit_multiple_context(
            &self,
            categories: InArray<'_, CategoryEntry>,
            fields: InArray<'_, FieldEntry>,
            data: InBuffer<'_>,
        ) -> Result;
        [7, V6_0_0..=V20_5_0] fn update_application_launch_time(&self) -> Result;
        [7, V21_0_0..] fn register_running_application_info(
            &self,
            application_id: ApplicationId,
            program_id: ProgramId,
        ) -> Result;
        [8, V6_0_0..=V20_5_0] fn clear_application_launch_time(&self) -> Result;
        [8, V21_0_0..] fn unregister_running_application_info(&self) -> Result;
        [9, V8_0_0..=V22_5_0] fn submit_attachment_deprecated(
            &self,
            name: InBuffer<'_>,
            data: InBuffer<'_>,
        ) -> Result<AttachmentId>;
        [10, V8_0_0..=V10_2_0] fn create_report_with_attachments_deprecated(
            &self,
            report_type: ReportType,
            context: InBuffer<'_>,
            data: InBuffer<'_>,
            attachment_ids: InBuffer<'_>,
        ) -> Result;
        [10, V11_0_0..=V16_1_0] fn create_report_with_attachments_deprecated2(
            &self,
            report_type: ReportType,
            context: InBuffer<'_>,
            data: InBuffer<'_>,
            attachment_ids: InBuffer<'_>,
            result: u32,
        ) -> Result;
        [10, V17_0_0..] fn create_report_with_attachments(
            &self,
            report_type: ReportType,
            context: InBuffer<'_>,
            data: InBuffer<'_>,
            attachment_ids: InBuffer<'_>,
            result: u32,
            options: CreateReportOptions,
        ) -> Result;
        [11, V11_0_0..] fn create_report_v1(
            &self,
            report_type: ReportType,
            context: InBuffer<'_>,
            data: InBuffer<'_>,
            meta_data: InBuffer<'_>,
            result: u32,
        ) -> Result;
        [12, V17_0_0..] fn create_report(
            &self,
            report_type: ReportType,
            context: InBuffer<'_>,
            data: InBuffer<'_>,
            meta_data: InBuffer<'_>,
            result: u32,
            options: CreateReportOptions,
        ) -> Result;
        [13, V20_0_0..=V22_5_0] fn submit_attachment_with_lz4_compression(
            &self,
            name: InBuffer<'_>,
            data: InBuffer<'_>,
        ) -> Result<AttachmentId>;
        [14, V20_0_0..] fn create_report_with_specified_report_id(
            &self,
            report_type: ReportType,
            context: InBuffer<'_>,
            data: InBuffer<'_>,
            meta_data: InBuffer<'_>,
            attachment_ids: InBuffer<'_>,
            result: u32,
            options: CreateReportOptions,
            report_id: ReportId,
        ) -> Result;
        [15, V23_0_0..] fn submit_attachment(
            &self,
            name: InBuffer<'_>,
            data: InBuffer<'_>,
            options: SubmitAttachmentOptions,
        ) -> Result<AttachmentId>;
        [20, V12_0_0..] fn register_running_applet(&self, program_id: ProgramId) -> Result;
        [21, V12_0_0..] fn unregister_running_applet(&self, program_id: ProgramId) -> Result;
        [22, V12_0_0..] fn update_applet_suspended_duration(
            &self,
            program_id: ProgramId,
            nanoseconds: i64,
        ) -> Result;
        [30, V12_0_0..] fn invalidate_forced_shutdown_detection(&self) -> Result;
        [40, V21_0_0..] fn wait_for_report_creation(&self) -> Result;
    }
}

interface! {
    /// The service `erpt:r` for programs that read reports.
    pub trait ISession(0x0039_5188) => SessionClient {
        [0] fn open_report(&self) -> Result<Object<dyn IReport>>;
        [1] fn open_manager(&self) -> Result<Object<dyn IManager>>;
        [2, V8_0_0..] fn open_attachment(&self) -> Result<Object<dyn IAttachment>>;
    }
}

interface! {
    /// Reads a report.
    pub trait IReport(0xE4CD_5A61) => ReportClient {
        [0] fn open(&self, id: ReportId) -> Result;
        /// Returns the number of bytes, which is zero at the end.
        [1] fn read(&self, buffer: OutBuffer<'_>) -> Result<u32>;
        /// Adds flags. No command takes them away.
        [2] fn set_flags(&self, flags: ReportFlags) -> Result;
        [3] fn get_flags(&self) -> Result<ReportFlags>;
        [4] fn close(&self) -> Result;
        [5] fn get_size(&self) -> Result<i64>;
    }
}

interface! {
    /// Lists and deletes reports.
    pub trait IManager(0x5CFC_C43F) => ManagerClient {
        /// Writes a [`ReportList`](crate::ReportList).
        [0] fn get_report_list(&self, list: OutBuffer<'_>, filter: ReportType) -> Result;
        /// Returns an event for new reports.
        [1] fn get_event(&self) -> Result<OutCopyHandle>;
        /// Deletes all reports.
        [2, V4_0_0..] fn cleanup_reports(&self) -> Result;
        [3, V5_0_0..] fn delete_report(&self, id: ReportId) -> Result;
        [4, V5_0_0..] fn get_storage_usage_statistics(&self) -> Result<StorageUsageStatistics>;
        /// Writes an [`AttachmentList`](crate::AttachmentList).
        [5, V8_0_0..=V19_0_1] fn get_attachment_list_deprecated(
            &self,
            list: OutBuffer<'_>,
            report_id: ReportId,
        ) -> Result;
        /// Writes an array of [`AttachmentInfo`](crate::AttachmentInfo) and returns their number.
        [6, V20_0_0..] fn get_attachment_list(&self, list: OutBuffer<'_>, report_id: ReportId)
            -> Result<u32>;
        [7, V22_0_0..] fn pop_notifiable_error_codes(
            &self,
            codes: OutStruct<'_, NotifiableErrorCodesData, AutoSelect>,
        ) -> Result;
        [10, V20_0_0..] fn get_report_size_max(&self) -> Result<u32>;
    }
}

interface! {
    /// Reads an attachment.
    pub trait IAttachment(0x10FC_4A69) => AttachmentClient {
        [0] fn open(&self, id: AttachmentId) -> Result;
        /// Returns the number of bytes, which is zero at the end.
        [1] fn read(&self, buffer: OutBuffer<'_>) -> Result<u32>;
        /// Adds flags. No command takes them away.
        [2] fn set_flags(&self, flags: AttachmentFlags) -> Result;
        [3] fn get_flags(&self) -> Result<AttachmentFlags>;
        [4] fn close(&self) -> Result;
        [5] fn get_size(&self) -> Result<i64>;
    }
}
