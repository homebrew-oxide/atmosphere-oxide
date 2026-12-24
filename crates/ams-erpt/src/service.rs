// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The commands of the services.

use alloc::sync::Arc;
use core::fmt;

use ams_fs::try_arc;
use ams_ncm_types::{ApplicationId, ProgramId};
use ams_os::sync::Mutex;
use ams_os::system_tick;
use ams_os::{ClearMode, SystemEvent};
use ams_results::{Error, erpt};
use ams_sf::{
    AutoSelect, InArray, InBuffer, InStruct, MapAlias, Object, OutBuffer, OutCopyHandle, OutStruct,
    Result,
};
use ams_time::SteadyClockTimePoint;
use ams_util::TimeSpan;
use bitflags::Flags;
use bytemuck::Zeroable;

use crate::files::{Place, Reader};
use crate::forced_shutdown;
use crate::journal::{FILE_BUFFER_SIZE, FileInfo, Journal, Record, release};
use crate::record::copy_data;
use crate::reporter::NewReport;
use crate::server::State;
use crate::{
    ATTACHMENT_NAME_SIZE, ATTACHMENT_SIZE_LIMIT, AttachmentFlags, AttachmentId, AttachmentInfo,
    AttachmentList, CategoryEntry, ContextEntry, ContextRecord, CreateReportOptions, ErrorReports,
    FieldEntry, IAttachment, IContext, IManager, IReport, ISession, MAX_ATTACHMENTS_PER_REPORT,
    MAX_CATEGORIES_PER_MULTIPLE, MAX_DATA_SIZE, MAX_FIELDS, MAX_FIELDS_PER_MULTIPLE, MAX_REPORTS,
    MultipleCategoryContextEntry, NotifiableErrorCodesData, ReportFlags, ReportId, ReportInfo,
    ReportList, ReportMetaData, ReportType, StorageUsageStatistics, SubmitAttachmentOptions,
};

/// The size that [`IManager::get_report_size_max`] returns.
const MAX_REPORT_SIZE: u32 = 0x3FF4F;

/// Reads the only value in a buffer.
fn read_exactly<T: bytemuck::Pod>(buffer: &InBuffer<'_>) -> Result<T> {
    if buffer.len() != size_of::<T>() {
        return Err(erpt::INVALID_ARGUMENT);
    }
    buffer.read(0).ok_or(erpt::INVALID_ARGUMENT)
}

fn read_meta_data(buffer: &InBuffer<'_>) -> Result<Option<ReportMetaData>> {
    match buffer.len() {
        0 => Ok(None),
        _ => read_exactly(buffer).map(Some),
    }
}

/// The attachments of a new report.
struct AttachmentIds {
    ids: [AttachmentId; MAX_ATTACHMENTS_PER_REPORT],
    count: usize,
}

impl AttachmentIds {
    fn read(buffer: &InBuffer<'_>) -> Result<Self> {
        let count = buffer.len() / size_of::<AttachmentId>();
        let mut ids = [AttachmentId::default(); MAX_ATTACHMENTS_PER_REPORT];
        let target = ids.get_mut(..count).ok_or(erpt::INVALID_ARGUMENT)?;
        buffer.copy_to(bytemuck::cast_slice_mut(target));
        Ok(Self { ids, count })
    }

    fn as_slice(&self) -> &[AttachmentId] {
        &self.ids[..self.count]
    }
}

impl State {
    /// Submits one category after the other.
    #[doc(alias = "SubmitMultipleContextImpl")]
    fn submit_categories(
        &mut self,
        categories: &InArray<'_, CategoryEntry>,
        fields: &InArray<'_, FieldEntry>,
        data: &InBuffer<'_>,
    ) -> Result {
        let (mut field_offset, mut data_offset) = (0, 0);
        for category in categories.iter() {
            let field_count = category.field_count as usize;
            let data_size = category.data_size as usize;
            if category.category.index().is_none()
                || field_count > MAX_FIELDS
                || data_size > MAX_DATA_SIZE
                || field_offset + field_count > fields.len()
                || data_offset + data_size > data.len()
            {
                return Err(erpt::INVALID_ARGUMENT);
            }

            let mut entry = ContextEntry::new(category.category);
            entry.field_count = category.field_count;
            for (index, target) in entry.fields[..field_count].iter_mut().enumerate() {
                *target = fields
                    .get(field_offset + index)
                    .ok_or(erpt::INVALID_ARGUMENT)?;
            }
            self.submit_entry(&entry, &data.skip(data_offset), data_size)?;
            field_offset += field_count;
            data_offset += data_size;
        }
        Ok(())
    }

    #[doc(alias = "SubmitContext")]
    fn submit_entry(&mut self, entry: &ContextEntry, data: &InBuffer<'_>, size: usize) -> Result {
        let data = copy_data(size, |target| {
            data.copy_to(target);
        })?;
        self.contexts
            .submit(ContextRecord::from_entry(entry, data)?)
    }
}

impl ErrorReports {
    /// Checks the arguments of a new report in the order of the server, and makes it.
    fn create(
        &self,
        report: &NewReport<'_>,
        context: &InBuffer<'_>,
        data: &InBuffer<'_>,
    ) -> Result {
        if report.report_type.index().is_none() {
            return Err(erpt::INVALID_ARGUMENT);
        }
        let entry: ContextEntry = read_exactly(context)?;
        self.with(|state| {
            let data = copy_data(data.len(), |target| {
                data.copy_to(target);
            })?;
            let record = ContextRecord::from_entry(&entry, data)?;
            state.create_report(report, record)
        })?;
        self.notify_all();
        Ok(())
    }

    #[doc(alias = "SubmitAttachmentImpl")]
    fn add_attachment(&self, name: &InBuffer<'_>, data: &InBuffer<'_>) -> Result<AttachmentId> {
        let size = data.len();
        if data.is_empty()
            || size > ATTACHMENT_SIZE_LIMIT
            || name.is_empty()
            || name.len() > ATTACHMENT_NAME_SIZE
        {
            return Err(erpt::INVALID_ARGUMENT);
        }
        let mut name_bytes = [0; ATTACHMENT_NAME_SIZE];
        name.copy_to(&mut name_bytes);
        self.with(|state| {
            let State {
                journal,
                files,
                platform,
                ..
            } = state;
            journal.submit_attachment(files, &**platform, &name_bytes, size, |output| {
                let mut chunk = [0; 0x200];
                let mut offset = 0;
                while offset < size {
                    let count = data.skip(offset).copy_to(&mut chunk);
                    output.write(&chunk[..count])?;
                    offset += count;
                }
                Ok(())
            })
        })
    }
}

impl IContext for ErrorReports {
    fn submit_context(&self, context: InBuffer<'_>, data: InBuffer<'_>) -> Result {
        let entry: ContextEntry = read_exactly(&context)?;
        let data = copy_data(data.len(), |target| {
            data.copy_to(target);
        })?;
        self.with(|state| {
            if state.forced_shutdown.submit(&entry, &data) {
                self.update.signal();
            }
            state
                .contexts
                .submit(ContextRecord::from_entry(&entry, data)?)
        })
    }

    fn create_report_v0(
        &self,
        report_type: ReportType,
        context: InBuffer<'_>,
        data: InBuffer<'_>,
        meta_data: InBuffer<'_>,
    ) -> Result {
        self.create_report_v1(report_type, context, data, meta_data, 0)
    }

    fn set_initial_launch_settings_completion_time(
        &self,
        time_point: SteadyClockTimePoint,
    ) -> Result {
        self.with(|state| {
            state.reporter.initial_launch = Some(time_point);
            Ok(())
        })
    }

    fn clear_initial_launch_settings_completion_time(&self) -> Result {
        self.with(|state| {
            state.reporter.initial_launch = None;
            Ok(())
        })
    }

    /// Does nothing. Since 12.0.0 the server itself remembers when it started.
    fn update_power_on_time(&self) -> Result {
        Ok(())
    }

    /// Does nothing. Since 12.0.0 the server itself remembers when it started.
    fn update_awake_time(&self) -> Result {
        Ok(())
    }

    fn create_report_with_additional_context(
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
    ) -> Result {
        self.with(|state| state.submit_categories(&categories, &fields, &additional_data))?;
        let result = self.create_report(report_type, context, data, meta_data, result, options);
        self.with(|state| {
            for category in categories.iter() {
                state.contexts.clear(category.category);
            }
            Ok(())
        })?;
        result
    }

    fn submit_multiple_category_context(
        &self,
        context: InStruct<'_, MultipleCategoryContextEntry, MapAlias>,
        data: InBuffer<'_>,
    ) -> Result {
        let context = context.read();
        let category_count = context.category_count as usize;
        if category_count > MAX_CATEGORIES_PER_MULTIPLE {
            return Err(erpt::INVALID_ARGUMENT);
        }
        self.with(|state| {
            let (mut field_offset, mut data_offset) = (0, 0);
            for index in 0..category_count {
                let field_count = context.field_counts[index] as usize;
                let data_size = context.data_sizes[index] as usize;
                if field_count > MAX_FIELDS
                    || field_offset + field_count > MAX_FIELDS_PER_MULTIPLE
                    || data_size > MAX_DATA_SIZE
                    || data_offset + data_size > data.len()
                {
                    return Err(erpt::INVALID_ARGUMENT);
                }
                let mut entry = ContextEntry::new(context.categories[index]);
                entry.version = context.version;
                entry.field_count = context.field_counts[index];
                entry.fields[..field_count]
                    .copy_from_slice(&context.fields[field_offset..][..field_count]);
                state.submit_entry(&entry, &data.skip(data_offset), data_size)?;
                field_offset += field_count;
                data_offset += data_size;
            }
            Ok(())
        })
    }

    fn submit_multiple_context(
        &self,
        categories: InArray<'_, CategoryEntry>,
        fields: InArray<'_, FieldEntry>,
        data: InBuffer<'_>,
    ) -> Result {
        self.with(|state| state.submit_categories(&categories, &fields, &data))
    }

    fn update_application_launch_time(&self) -> Result {
        self.with(|state| {
            state.reporter.application_launch = Some(system_tick());
            Ok(())
        })
    }

    /// Only the ID of the application counts.
    fn register_running_application_info(
        &self,
        application_id: ApplicationId,
        _program_id: ProgramId,
    ) -> Result {
        self.with(|state| {
            state
                .reporter
                .applets
                .set_running_application(application_id);
            Ok(())
        })
    }

    fn clear_application_launch_time(&self) -> Result {
        self.with(|state| {
            state.reporter.application_launch = None;
            Ok(())
        })
    }

    fn unregister_running_application_info(&self) -> Result {
        self.with(|state| {
            let applets = &mut state.reporter.applets;
            applets.set_running_application(ApplicationId::INVALID);
            Ok(())
        })
    }

    fn submit_attachment_deprecated(
        &self,
        name: InBuffer<'_>,
        data: InBuffer<'_>,
    ) -> Result<AttachmentId> {
        self.add_attachment(&name, &data)
    }

    fn create_report_with_attachments_deprecated(
        &self,
        report_type: ReportType,
        context: InBuffer<'_>,
        data: InBuffer<'_>,
        attachment_ids: InBuffer<'_>,
    ) -> Result {
        let options = CreateReportOptions::empty();
        self.create_report_with_attachments(report_type, context, data, attachment_ids, 0, options)
    }

    fn create_report_with_attachments_deprecated2(
        &self,
        report_type: ReportType,
        context: InBuffer<'_>,
        data: InBuffer<'_>,
        attachment_ids: InBuffer<'_>,
        result: u32,
    ) -> Result {
        let options = CreateReportOptions::empty();
        self.create_report_with_attachments(
            report_type,
            context,
            data,
            attachment_ids,
            result,
            options,
        )
    }

    fn create_report_with_attachments(
        &self,
        report_type: ReportType,
        context: InBuffer<'_>,
        data: InBuffer<'_>,
        attachment_ids: InBuffer<'_>,
        result: u32,
        options: CreateReportOptions,
    ) -> Result {
        let attachments = AttachmentIds::read(&attachment_ids)?;
        let report = NewReport {
            error: Error::check(result).err(),
            attachments: attachments.as_slice(),
            options,
            ..NewReport::new(report_type)
        };
        self.create(&report, &context, &data)
    }

    fn create_report_v1(
        &self,
        report_type: ReportType,
        context: InBuffer<'_>,
        data: InBuffer<'_>,
        meta_data: InBuffer<'_>,
        result: u32,
    ) -> Result {
        let options = CreateReportOptions::empty();
        self.create_report(report_type, context, data, meta_data, result, options)
    }

    fn create_report(
        &self,
        report_type: ReportType,
        context: InBuffer<'_>,
        data: InBuffer<'_>,
        meta_data: InBuffer<'_>,
        result: u32,
        options: CreateReportOptions,
    ) -> Result {
        let report = NewReport {
            error: Error::check(result).err(),
            meta_data: read_meta_data(&meta_data)?,
            options,
            ..NewReport::new(report_type)
        };
        self.create(&report, &context, &data)
    }

    fn submit_attachment_with_lz4_compression(
        &self,
        name: InBuffer<'_>,
        data: InBuffer<'_>,
    ) -> Result<AttachmentId> {
        self.add_attachment(&name, &data)
    }

    fn create_report_with_specified_report_id(
        &self,
        report_type: ReportType,
        context: InBuffer<'_>,
        data: InBuffer<'_>,
        meta_data: InBuffer<'_>,
        attachment_ids: InBuffer<'_>,
        result: u32,
        options: CreateReportOptions,
        report_id: ReportId,
    ) -> Result {
        let attachments = AttachmentIds::read(&attachment_ids)?;
        let report = NewReport {
            report_type,
            error: Error::check(result).err(),
            meta_data: read_meta_data(&meta_data)?,
            attachments: attachments.as_slice(),
            options,
            id: Some(report_id),
        };
        self.create(&report, &context, &data)
    }

    fn submit_attachment(
        &self,
        name: InBuffer<'_>,
        data: InBuffer<'_>,
        _options: SubmitAttachmentOptions,
    ) -> Result<AttachmentId> {
        self.add_attachment(&name, &data)
    }

    fn register_running_applet(&self, program_id: ProgramId) -> Result {
        self.with(|state| {
            state.reporter.applets.register(program_id);
            Ok(())
        })
    }

    fn unregister_running_applet(&self, program_id: ProgramId) -> Result {
        self.with(|state| {
            state.reporter.applets.unregister(program_id);
            Ok(())
        })
    }

    fn update_applet_suspended_duration(&self, program_id: ProgramId, nanoseconds: i64) -> Result {
        self.with(|state| {
            let duration = TimeSpan::from_nanos(nanoseconds);
            state.reporter.applets.set_suspended(program_id, duration);
            Ok(())
        })
    }

    fn invalidate_forced_shutdown_detection(&self) -> Result {
        self.with(|state| {
            // The system does not tell clients about errors here.
            let _ = forced_shutdown::invalidate(&state.files);
            Ok(())
        })
    }

    /// Does nothing, also in the original.
    fn wait_for_report_creation(&self) -> Result {
        Ok(())
    }
}

impl ISession for ErrorReports {
    fn open_report(&self) -> Result<Object<dyn IReport>> {
        let reports = self.owner()?;
        let report = reports.report_objects.insert(OpenFile::new(reports));
        report.ok_or(erpt::OUT_OF_MEMORY)
    }

    fn open_manager(&self) -> Result<Object<dyn IManager>> {
        let reports = self.owner()?;
        let manager = reports.manager_objects.insert(Manager::new(reports)?);
        manager.ok_or(erpt::OUT_OF_MEMORY)
    }

    fn open_attachment(&self) -> Result<Object<dyn IAttachment>> {
        let reports = self.owner()?;
        let attachment = reports.attachment_objects.insert(OpenFile::new(reports));
        attachment.ok_or(erpt::OUT_OF_MEMORY)
    }
}

/// A file that a client can open.
pub(crate) trait Openable: FileInfo {
    fn find(journal: &Journal, id: Self::Id) -> Option<&Record<Self>>;
}

impl Openable for ReportInfo {
    fn find(journal: &Journal, id: ReportId) -> Option<&Record<Self>> {
        journal.report(id)
    }
}

impl Openable for AttachmentInfo {
    fn find(journal: &Journal, id: AttachmentId) -> Option<&Record<Self>> {
        journal.attachment(id)
    }
}

/// Reads a report or an attachment for a client.
pub(crate) struct OpenFile<T: Openable> {
    reports: &'static ErrorReports,
    file: Mutex<Option<(Record<T>, Reader)>>,
}

#[doc(alias = "ReportImpl")]
pub(crate) type Report = OpenFile<ReportInfo>;
#[doc(alias = "AttachmentImpl")]
pub(crate) type Attachment = OpenFile<AttachmentInfo>;

impl<T: Openable> OpenFile<T> {
    const fn new(reports: &'static ErrorReports) -> Self {
        Self {
            reports,
            file: Mutex::new(None),
        }
    }

    /// Calls `f` with the open file.
    fn with<R>(&self, f: impl FnOnce(&State, &Record<T>, &mut Reader) -> Result<R>) -> Result<R> {
        let mut file = self.file.lock();
        let (record, reader) = file.as_mut().ok_or(erpt::NOT_INITIALIZED)?;
        self.reports.with(|state| f(state, record, reader))
    }

    fn open_file(&self, id: T::Id) -> Result {
        let mut file = self.file.lock();
        if file.is_some() {
            return Err(erpt::ALREADY_INITIALIZED);
        }
        *file = Some(self.reports.with(|state| {
            let record = T::find(&state.journal, id).ok_or(erpt::NOT_FOUND)?;
            let path = T::path(id)?;
            let reader = state
                .files
                .open(Place::SaveData, path.as_path(), FILE_BUFFER_SIZE)?;
            Ok((Arc::clone(record), reader))
        })?);
        Ok(())
    }

    fn read_file(&self, buffer: &mut OutBuffer<'_>) -> Result<u32> {
        self.with(|state, _, reader| {
            state.files.check_access()?;
            let size = reader.read_with(buffer.len(), |offset, bytes| {
                buffer.skip(offset).copy_from(bytes);
            })?;
            Ok(size as u32)
        })
    }

    fn add_flags(&self, flags: T::Flags) -> Result {
        self.with(|state, record, _| {
            {
                let mut info = record.lock();
                let old = info.flags();
                if old.contains(flags) {
                    return Ok(());
                }
                *old = old.union(flags);
            }
            state.journal.commit(&state.files)
        })
    }

    fn flags(&self) -> Result<T::Flags> {
        self.with(|_, record, _| Ok(*record.lock().flags()))
    }

    fn file_size(&self) -> Result<i64> {
        self.with(|state, record, _| {
            let path = T::path(record.lock().id())?;
            state.files.size(Place::SaveData, path.as_path())
        })
    }

    fn close_file(&self) {
        let Some((record, reader)) = self.file.lock().take() else {
            return;
        };
        // The files are there for as long as there are clients.
        let _ = self.reports.with(|state| {
            state.files.close(reader);
            release(&state.files, record);
            Ok(())
        });
    }
}

impl<T: Openable> Drop for OpenFile<T> {
    fn drop(&mut self) {
        self.close_file();
    }
}

impl<T: Openable> fmt::Debug for OpenFile<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenFile").finish_non_exhaustive()
    }
}

macro_rules! implement_open_file {
    ($interface:ident for $object:ident, $id:ty, $flags:ty) => {
        impl $interface for $object {
            fn open(&self, id: $id) -> Result {
                self.open_file(id)
            }

            fn read(&self, mut buffer: OutBuffer<'_>) -> Result<u32> {
                self.read_file(&mut buffer)
            }

            fn set_flags(&self, flags: $flags) -> Result {
                self.add_flags(flags)
            }

            fn get_flags(&self) -> Result<$flags> {
                self.flags()
            }

            fn close(&self) -> Result {
                self.close_file();
                Ok(())
            }

            fn get_size(&self) -> Result<i64> {
                self.file_size()
            }
        }
    };
}

implement_open_file!(IReport for Report, ReportId, ReportFlags);
implement_open_file!(IAttachment for Attachment, AttachmentId, AttachmentFlags);

/// Lists and deletes reports for a client.
#[doc(alias = "ManagerImpl")]
pub(crate) struct Manager {
    reports: &'static ErrorReports,
    event: Arc<SystemEvent>,
}

impl Manager {
    fn new(reports: &'static ErrorReports) -> Result<Self> {
        let event = SystemEvent::create(ClearMode::Auto, true)?;
        let event = try_arc(event, erpt::OUT_OF_MEMORY)?;
        let mut managers = reports.managers.lock();
        if managers.try_reserve(1).is_err() {
            return Err(erpt::OUT_OF_MEMORY);
        }
        managers.push(Arc::clone(&event));
        Ok(Self { reports, event })
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        let mut managers = self.reports.managers.lock();
        managers.retain(|event| !Arc::ptr_eq(event, &self.event));
    }
}

impl IManager for Manager {
    fn get_report_list(&self, mut list: OutBuffer<'_>, filter: ReportType) -> Result {
        if list.len() != size_of::<ReportList>() {
            return Err(erpt::INVALID_ARGUMENT);
        }
        self.reports.with(|state| {
            let mut count = 0;
            for info in state.journal.reports(filter).take(MAX_REPORTS) {
                let offset = core::mem::offset_of!(ReportList, reports);
                list.write(offset + count * size_of::<ReportInfo>(), &info);
                count += 1;
            }
            list.write(0, &(count as u32));
            Ok(())
        })
    }

    fn get_event(&self) -> Result<OutCopyHandle> {
        let SystemEvent::Kernel(event) = &*self.event else {
            return Err(erpt::NOT_INITIALIZED);
        };
        Ok(event
            .readable()
            .map_or(OutCopyHandle::NONE, OutCopyHandle::Kept))
    }

    fn cleanup_reports(&self) -> Result {
        self.reports.with(|state| {
            state.journal.clear(&state.files);
            state.notifiable.clear();
            state.journal.commit(&state.files)
        })
    }

    fn delete_report(&self, id: ReportId) -> Result {
        self.reports.with(|state| {
            state.journal.delete_report(&state.files, id)?;
            state.journal.commit(&state.files)
        })
    }

    fn get_storage_usage_statistics(&self) -> Result<StorageUsageStatistics> {
        self.reports.with(|state| {
            let journal = &state.journal;
            let [transmitted_count, untransmitted_count] = journal.deleted_counts();
            let sizes = journal
                .reports(ReportType::ANY)
                .map(|info| info.report_size);
            let mut statistics = StorageUsageStatistics::zeroed();
            statistics.journal_uuid = journal.id();
            statistics.used_storage_size = journal.used_storage();
            statistics.max_report_size = sizes.fold(0, i64::max);
            statistics.report_count = journal.report_counts();
            statistics.transmitted_count = transmitted_count;
            statistics.untransmitted_count = untransmitted_count;
            Ok(statistics)
        })
    }

    fn get_attachment_list_deprecated(
        &self,
        mut list: OutBuffer<'_>,
        report_id: ReportId,
    ) -> Result {
        if list.len() != size_of::<AttachmentList>() {
            return Err(erpt::INVALID_ARGUMENT);
        }
        let offset = core::mem::offset_of!(AttachmentList, attachments);
        let count = self.write_attachments(&mut list.skip(offset), report_id)?;
        list.write(0, &count);
        Ok(())
    }

    fn get_attachment_list(&self, mut list: OutBuffer<'_>, report_id: ReportId) -> Result<u32> {
        self.write_attachments(&mut list, report_id)
    }

    fn pop_notifiable_error_codes(
        &self,
        mut codes: OutStruct<'_, NotifiableErrorCodesData, AutoSelect>,
    ) -> Result {
        self.reports.with(|state| {
            codes.write(&state.notifiable.take(&state.system_info));
            Ok(())
        })
    }

    fn get_report_size_max(&self) -> Result<u32> {
        Ok(MAX_REPORT_SIZE)
    }
}

impl Manager {
    /// Writes as many attachments of a report as there is room for, and returns their number.
    fn write_attachments(&self, list: &mut OutBuffer<'_>, owner: ReportId) -> Result<u32> {
        let max = list.len() / size_of::<AttachmentInfo>();
        self.reports.with(|state| {
            let mut count = 0;
            for info in state.journal.attachments(owner, max)? {
                list.write(count * size_of::<AttachmentInfo>(), &info);
                count += 1;
            }
            Ok(count as u32)
        })
    }
}

impl fmt::Debug for Manager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Manager").finish_non_exhaustive()
    }
}
