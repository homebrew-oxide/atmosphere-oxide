// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The list of the reports and attachments in the save data.

use alloc::sync::Arc;
use alloc::vec::Vec;

use ams_fs::path::PathBuf;
use ams_fs::{Path, try_arc};
use ams_os::sync::Mutex;
use ams_os::target_firmware;
use ams_results::{Result, erpt};
use ams_sf::TargetFirmware;
use ams_util::{KIB, MIB};
use bytemuck::{Pod, Zeroable};

use crate::files::{Files, Place, Reader, attachment_path, report_path};
use crate::format::Output;
use crate::platform::copy_text;
use crate::{
    ATTACHMENT_SIZE_LIMIT, AttachmentFlags, AttachmentId, AttachmentInfo, MAX_ATTACHMENTS,
    MAX_REPORTS, Platform, ReportFlags, ReportId, ReportInfo, ReportType,
};

const JOURNAL_PATH: Path<'static> = Path::from_static("/journal");
const JOURNAL_BUFFER_SIZE: usize = 4 * KIB;
/// The size of the buffers for reports and attachments.
pub(crate) const FILE_BUFFER_SIZE: usize = KIB;

const JOURNAL_VERSION: i32 = 1;
/// Attachments get no space while the others use more than this.
#[doc(alias = "AttachmentUsedStorageMax")]
const MAX_ATTACHMENT_STORAGE: u32 = 4 * MIB as u32;
/// Since 20.0.0 a list of attachments has at least this many entries.
const MIN_ATTACHMENT_LIST: usize = 10;

/// What the journal knows about a file.
pub(crate) trait FileInfo: Pod + Send {
    type Id: PartialEq + Copy;
    type Flags: bitflags::Flags + Copy;

    fn id(&self) -> Self::Id;
    fn flags(&mut self) -> &mut Self::Flags;
    fn size(&mut self) -> &mut i64;
    fn path(id: Self::Id) -> Result<PathBuf>;
}

impl FileInfo for ReportInfo {
    type Id = ReportId;
    type Flags = ReportFlags;

    fn id(&self) -> ReportId {
        self.id
    }

    fn flags(&mut self) -> &mut ReportFlags {
        &mut self.flags
    }

    fn size(&mut self) -> &mut i64 {
        &mut self.report_size
    }

    fn path(id: ReportId) -> Result<PathBuf> {
        report_path(id)
    }
}

impl FileInfo for AttachmentInfo {
    type Id = AttachmentId;
    type Flags = AttachmentFlags;

    fn id(&self) -> AttachmentId {
        self.attachment_id
    }

    fn flags(&mut self) -> &mut AttachmentFlags {
        &mut self.flags
    }

    fn size(&mut self) -> &mut i64 {
        &mut self.attachment_size
    }

    fn path(id: AttachmentId) -> Result<PathBuf> {
        attachment_path(id)
    }
}

/// An entry of the journal. A client that reads the file has one more reference to it, so that the
/// file stays when the entry goes away.
#[doc(alias = "JournalRecord")]
pub(crate) type Record<T> = Arc<Mutex<T>>;

/// Gives up a reference, and deletes the file with the last one.
pub(crate) fn release<T: FileInfo>(files: &Files, record: Record<T>) {
    if let Some(info) = Arc::into_inner(record) {
        // If this fails, nobody can do anything about the file.
        let _ = T::path(info.into_inner().id())
            .and_then(|path| files.delete(Place::SaveData, path.as_path()));
    }
}

/// Entries from the oldest to the newest.
struct Records<T>(Vec<Record<T>>);

impl<T: FileInfo> Records<T> {
    fn find(&self, id: T::Id) -> Option<&Record<T>> {
        self.0.iter().find(|record| record.lock().id() == id)
    }

    /// Returns the position of the oldest entry for which `check` is true.
    fn position(&self, check: impl Fn(&T) -> bool) -> Option<usize> {
        self.0.iter().position(|record| check(&record.lock()))
    }

    fn push(&mut self, record: Record<T>) -> Result {
        if self.0.try_reserve(1).is_err() {
            return Err(erpt::OUT_OF_MEMORY);
        }
        self.0.push(record);
        Ok(())
    }

    fn clear(&mut self, files: &Files) {
        // The newest file goes first.
        while let Some(record) = self.0.pop() {
            release(files, record);
        }
    }

    fn used_storage(&self) -> u32 {
        let sizes = self.0.iter().map(|record| *record.lock().size() as u32);
        sizes.fold(0, u32::wrapping_add)
    }

    #[doc(alias = "CommitJournal")]
    fn write(&self, output: &mut dyn Output) -> Result {
        output.write(&(self.0.len() as u32).to_le_bytes())?;
        for record in &self.0 {
            output.write(bytemuck::bytes_of(&*record.lock()))?;
        }
        Ok(())
    }
}

fn read<T: Pod>(reader: &mut Reader) -> Result<T> {
    let mut value = T::zeroed();
    reader.read_exact(bytemuck::bytes_of_mut(&mut value), erpt::CORRUPT_JOURNAL)?;
    Ok(value)
}

fn read_count(reader: &mut Reader, max: usize) -> Result<u32> {
    let count: u32 = read(reader)?;
    if count as usize > max {
        return Err(erpt::CORRUPT_JOURNAL);
    }
    Ok(count)
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct JournalMeta {
    version: i32,
    transmitted_count: [u32; ReportType::COUNT],
    untransmitted_count: [u32; ReportType::COUNT],
    id: [u8; 16],
    reserved: [u32; 4],
}

const _: () = assert!(size_of::<JournalMeta>() == 0x34);

pub(crate) struct Journal {
    reports: Records<ReportInfo>,
    attachments: Records<AttachmentInfo>,
    meta: JournalMeta,
}

impl Journal {
    pub const fn new() -> Self {
        Self {
            reports: Records(Vec::new()),
            attachments: Records(Vec::new()),
            // Without a file, the journal has no ID.
            meta: JournalMeta {
                version: 0,
                transmitted_count: [0; ReportType::COUNT],
                untransmitted_count: [0; ReportType::COUNT],
                id: [0; 16],
                reserved: [0; 4],
            },
        }
    }

    /// Writes the journal and makes all changes of the save data permanent.
    pub fn commit(&self, files: &Files) -> Result {
        files.write(
            Place::SaveData,
            JOURNAL_PATH,
            JOURNAL_BUFFER_SIZE,
            |writer| {
                self.reports.write(writer)?;
                writer.write(bytemuck::bytes_of(&self.meta))?;
                self.attachments.write(writer)
            },
        )?;
        files.commit()
    }

    /// Reads the journal. After an error the parts in front of it are still there.
    pub fn restore(&mut self, files: &Files, platform: &dyn Platform) -> Result {
        let mut reader = files.open(Place::SaveData, JOURNAL_PATH, JOURNAL_BUFFER_SIZE)?;

        let count = read_count(&mut reader, MAX_REPORTS)?;
        if let Err(error) = self.restore_reports(files, &mut reader, count) {
            self.reports.clear(files);
            return Err(error);
        }

        self.meta = read(&mut reader).unwrap_or_else(|_| JournalMeta {
            version: JOURNAL_VERSION,
            id: platform.new_uuid().0,
            ..JournalMeta::zeroed()
        });

        let count = read_count(&mut reader, MAX_ATTACHMENTS)?;
        if let Err(error) = self.restore_attachments(files, &mut reader, count) {
            self.attachments.clear(files);
            return Err(error);
        }
        Ok(())
    }

    fn restore_reports(&mut self, files: &Files, reader: &mut Reader, count: u32) -> Result {
        for _ in 0..count {
            let mut info: ReportInfo = read(reader)?;
            if info.report_type.index().is_none() {
                return Err(erpt::CORRUPT_JOURNAL);
            }
            if info.report_size == 0 {
                info.report_size = files
                    .size(Place::SaveData, report_path(info.id)?.as_path())
                    .map_err(|_| erpt::CORRUPT_JOURNAL)?;
            }
            self.store_report(files, new_record(info)?)?;
        }
        Ok(())
    }

    fn restore_attachments(&mut self, files: &Files, reader: &mut Reader, count: u32) -> Result {
        for _ in 0..count {
            let mut info: AttachmentInfo = read(reader)?;
            let path = attachment_path(info.attachment_id)?;
            let Ok(size) = files.size(Place::SaveData, path.as_path()) else {
                continue;
            };
            info.attachment_size = size;

            let has_owner = info.flags.contains(AttachmentFlags::HAS_OWNER);
            if has_owner && self.report(info.owner_report_id).is_some() {
                self.store_attachment(new_record(info)?)?;
            } else {
                // If this fails, the file is still there the next time.
                let _ = files.delete(Place::SaveData, path.as_path());
            }
        }
        Ok(())
    }

    #[doc(alias = "Retrieve")]
    pub fn report(&self, id: ReportId) -> Option<&Record<ReportInfo>> {
        self.reports.find(id)
    }

    #[doc(alias = "Retrieve")]
    pub fn attachment(&self, id: AttachmentId) -> Option<&Record<AttachmentInfo>> {
        self.attachments.find(id)
    }

    /// Returns the reports from the newest to the oldest.
    pub fn reports(&self, filter: ReportType) -> impl Iterator<Item = ReportInfo> {
        let infos = self.reports.0.iter().rev().map(|record| *record.lock());
        infos.filter(move |info| filter == ReportType::ANY || filter == info.report_type)
    }

    /// Returns the attachments of a report from the newest to the oldest, for a list with room for
    /// `max` of them.
    #[doc(alias = "GetAttachmentList")]
    pub fn attachments(
        &self,
        owner: ReportId,
        max: usize,
    ) -> Result<impl Iterator<Item = AttachmentInfo>> {
        if target_firmware() >= TargetFirmware::V20_0_0 && max < MIN_ATTACHMENT_LIST {
            return Err(erpt::TOO_MANY_OUT_ATTACHMENTS);
        }
        let infos = self.attachments.0.iter().rev().map(|record| *record.lock());
        let infos = infos.filter(move |info| info.owner_report_id == owner);
        Ok(infos.take(max))
    }

    pub fn id(&self) -> [u8; 16] {
        self.meta.id
    }

    /// Returns how many reports were deleted for new ones after and before someone sent them.
    #[doc(alias("GetTransmittedCount", "GetUntransmittedCount"))]
    pub fn deleted_counts(&self) -> [[u32; ReportType::COUNT]; 2] {
        [self.meta.transmitted_count, self.meta.untransmitted_count]
    }

    #[doc(alias = "GetStoredReportCount")]
    pub fn report_counts(&self) -> [u32; ReportType::COUNT] {
        let mut counts = [0; ReportType::COUNT];
        for record in &self.reports.0 {
            // The journal has no reports of other types.
            if let Some(index) = record.lock().report_type.index() {
                counts[index] += 1;
            }
        }
        counts
    }

    #[doc(alias = "GetUsedStorage")]
    pub fn used_storage(&self) -> u32 {
        let attachments = self.attachments.used_storage();
        self.reports.used_storage().wrapping_add(attachments)
    }

    /// Adds a report, and deletes an old one if there are too many.
    #[doc(alias = "StoreRecord")]
    pub fn store_report(&mut self, files: &Files, record: Record<ReportInfo>) -> Result {
        let info = *record.lock();
        if self.report(info.id).is_some() {
            return Err(erpt::ALREADY_EXISTS);
        }
        if self.reports.0.len() >= MAX_REPORTS {
            // The other type loses a report only if it has more of them.
            let counts = self.report_counts();
            let mut most_used = info.report_type;
            for (index, &count) in counts.iter().enumerate() {
                if most_used
                    .index()
                    .is_none_or(|most_used| count > counts[most_used])
                {
                    most_used = ReportType(index as u32);
                }
            }
            if let Some(oldest) = self.reports.position(|info| info.report_type == most_used) {
                self.remove_report(files, oldest, true, false);
            }
        }
        self.reports.push(record)
    }

    #[doc(alias = "EraseReportImpl")]
    fn remove_report(
        &mut self,
        files: &Files,
        position: usize,
        is_counted: bool,
        has_attachments: bool,
    ) {
        let record = self.reports.0.remove(position);
        let info = *record.lock();
        if is_counted && let Some(index) = info.report_type.index() {
            let count = match info.flags.contains(ReportFlags::TRANSMITTED) {
                true => &mut self.meta.transmitted_count[index],
                false => &mut self.meta.untransmitted_count[index],
            };
            *count = count.wrapping_add(1);
        }
        if has_attachments || info.flags.contains(ReportFlags::HAS_ATTACHMENT) {
            self.delete_attachments(files, info.id);
        }
        release(files, record);
    }

    #[doc(alias = "Delete")]
    pub fn delete_report(&mut self, files: &Files, id: ReportId) -> Result {
        let position = self.reports.position(|info| info.id == id);
        self.remove_report(files, position.ok_or(erpt::INVALID_ARGUMENT)?, false, false);
        Ok(())
    }

    /// Deletes the oldest report that has attachments.
    fn delete_report_with_attachments(&mut self, files: &Files) -> Result {
        let has_attachment = |info: &ReportInfo| info.flags.contains(ReportFlags::HAS_ATTACHMENT);
        let position = self.reports.position(has_attachment);
        self.remove_report(files, position.ok_or(erpt::NOT_FOUND)?, true, true);
        Ok(())
    }

    /// Deletes all reports and attachments.
    #[doc(alias("CleanupReports", "CleanupAttachments"))]
    pub fn clear(&mut self, files: &Files) {
        self.reports.clear(files);
        self.attachments.clear(files);
    }

    #[doc(alias = "StoreRecord")]
    fn store_attachment(&mut self, record: Record<AttachmentInfo>) -> Result {
        let id = record.lock().attachment_id;
        if self.attachment(id).is_some() {
            return Err(erpt::ALREADY_EXISTS);
        }
        self.attachments.push(record)
    }

    pub fn delete_attachments(&mut self, files: &Files, owner: ReportId) {
        let is_owned = |record: &mut Record<AttachmentInfo>| record.lock().owner_report_id == owner;
        for record in self.attachments.0.extract_if(.., is_owned) {
            release(files, record);
        }
    }

    /// Gives an attachment to a report.
    pub fn set_owner(&self, id: AttachmentId, owner: ReportId) -> Result {
        let record = self.attachment(id).ok_or(erpt::INVALID_ARGUMENT)?;
        let mut info = record.lock();
        if info.flags.contains(AttachmentFlags::HAS_OWNER) {
            return Err(erpt::ALREADY_OWNED);
        }
        info.owner_report_id = owner;
        info.flags |= AttachmentFlags::HAS_OWNER;
        Ok(())
    }

    /// Writes an attachment, which waits for a report then.
    ///
    /// The next [`Self::commit`] makes it permanent.
    pub fn submit_attachment(
        &mut self,
        files: &Files,
        platform: &dyn Platform,
        name: &[u8],
        size: usize,
        write: impl FnOnce(&mut dyn Output) -> Result,
    ) -> Result<AttachmentId> {
        if !(1..ATTACHMENT_SIZE_LIMIT).contains(&size) {
            return Err(erpt::INVALID_ARGUMENT);
        }
        while self.attachments.used_storage() > MAX_ATTACHMENT_STORAGE {
            self.delete_report_with_attachments(files)?;
        }

        let id = AttachmentId::new(platform.new_uuid());
        let mut info = AttachmentInfo::default();
        info.attachment_id = id;
        info.attachment_size = size as i64;
        copy_text(&mut info.attachment_name, name);
        let record = new_record(info)?;
        let path = attachment_path(id)?;
        files.write(
            Place::SaveData,
            path.as_path(),
            FILE_BUFFER_SIZE,
            |writer| write(writer),
        )?;
        self.store_attachment(record)?;
        Ok(id)
    }
}

pub(crate) fn new_record<T: FileInfo>(info: T) -> Result<Record<T>> {
    try_arc(Mutex::new(info), erpt::OUT_OF_MEMORY)
}
