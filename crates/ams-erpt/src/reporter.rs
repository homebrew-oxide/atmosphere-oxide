// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Makes reports.

use ams_err::ContextDescriptor;
use ams_ncm_types::{ApplicationId, ProgramId};
use ams_os::{system_tick, target_firmware, tick_to_time_span};
use ams_results::{Error, Result, erpt};
use ams_sf::TargetFirmware;
use ams_svc::{LimitableResource, Tick};
use ams_time::{PosixTime, SteadyClockTimePoint};
use ams_util::TimeSpan;

use crate::cipher::Cipher;
use crate::files::{Files, Place, report_path};
use crate::journal::{FILE_BUFFER_SIZE, new_record};
use crate::notifiable::NotifiableError;
use crate::platform::{copy_text, until_zero};
use crate::record::Contexts;
use crate::server::State;
use crate::{
    AttachmentId, CategoryId, ContextRecord, CreateReportOptions, ERROR_CODE_SIZE, FieldEntry,
    FieldId, FieldType, Platform, PublicKey, ReportFlags, ReportId, ReportInfo, ReportMetaData,
    ReportType, storage_info,
};

/// The memory for the strings that the server adds to a report.
const AUTO_DATA_SIZE: usize = 0x300;
const SERIAL_NUMBER_SIZE: usize = 24;

fn seconds_between(start: Tick, end: Tick) -> i64 {
    elapsed(start, end).as_secs()
}

fn elapsed(start: Tick, end: Tick) -> TimeSpan {
    tick_to_time_span(Tick(end.0.wrapping_sub(start.0)))
}

/// A running applet. Without one the program ID is not valid.
#[derive(Clone, Copy)]
struct Applet {
    program_id: ProgramId,
    start: Tick,
    suspended: TimeSpan,
}

const NO_APPLET: Applet = Applet {
    program_id: ProgramId::INVALID,
    start: Tick(0),
    suspended: TimeSpan::ZERO,
};

#[doc(alias = "AppletActiveTimeInfoList")]
pub(crate) struct Applets {
    list: [Applet; 8],
    running_application: ApplicationId,
}

impl Applets {
    const fn new() -> Self {
        Self {
            list: [NO_APPLET; 8],
            running_application: ApplicationId::INVALID,
        }
    }

    fn find(&self, program_id: ProgramId) -> Option<&Applet> {
        self.list
            .iter()
            .find(|applet| applet.program_id == program_id)
    }

    /// Changes the first applet with an ID. More applets than expected and unknown ones are
    /// ignored.
    fn update(&mut self, program_id: ProgramId, update: impl FnOnce(&mut Applet)) {
        let is_same = |applet: &&mut Applet| applet.program_id == program_id;
        if let Some(applet) = self.list.iter_mut().find(is_same) {
            update(applet);
        }
    }

    #[doc(alias = "RegisterRunningApplet")]
    pub fn register(&mut self, program_id: ProgramId) {
        self.update(ProgramId::INVALID, |applet| {
            *applet = Applet {
                program_id,
                start: system_tick(),
                suspended: TimeSpan::ZERO,
            };
        });
    }

    #[doc(alias = "UnregisterRunningApplet")]
    pub fn unregister(&mut self, program_id: ProgramId) {
        self.update(program_id, |applet| *applet = NO_APPLET);
    }

    #[doc(alias = "UpdateAppletSuspendedDuration")]
    pub fn set_suspended(&mut self, program_id: ProgramId, duration: TimeSpan) {
        self.update(program_id, |applet| applet.suspended = duration);
    }

    /// Sets the running application, or [`ApplicationId::INVALID`] if there is none.
    #[doc(alias("RegisterRunningApplicationInfo", "UnregisterRunningApplicationInfo"))]
    pub fn set_running_application(&mut self, id: ApplicationId) {
        self.running_application = id;
    }

    #[doc(alias = "GetApplicationStartTick")]
    fn application_start(&self) -> Option<Tick> {
        if self.running_application == ApplicationId::INVALID {
            return None;
        }
        // The system compares the ID of the application with the ones of programs here. They are
        // the same for all but the additional programs of an application.
        let applet = self.find(ProgramId(self.running_application.0))?;
        Some(applet.start)
    }

    #[doc(alias = "GetActiveDuration")]
    fn active_duration(&self, program_id: ProgramId) -> Option<TimeSpan> {
        let applet = self.find(program_id)?;
        let duration = elapsed(applet.start, system_tick());
        Some(TimeSpan::from_nanos(
            duration
                .as_nanos()
                .wrapping_sub(applet.suspended.as_nanos()),
        ))
    }
}

/// Stops programs that report the same error again and again.
#[doc(alias = "ThrottleState")]
struct Throttle {
    time_span: TimeSpan,
    last_error_code: [u8; ERROR_CODE_SIZE],
    consecutive_count: u32,
    last_tick: Tick,
}

impl Throttle {
    const MAX_CONSECUTIVE: u32 = 5;

    #[doc(alias = "IsThrottledReport")]
    fn is_too_much(
        &mut self,
        record: &ContextRecord,
        report_type: ReportType,
        error_code: &[u8; ERROR_CODE_SIZE],
    ) -> bool {
        let is_crash = record
            .field(FieldId::CRASH_REPORT_FLAG)
            .is_some_and(FieldEntry::is_true);
        if report_type == ReportType::VISIBLE || is_crash {
            return false;
        }

        let now = system_tick();
        let is_recent = elapsed(self.last_tick, now) < self.time_span;
        if self.last_error_code != *error_code || !is_recent {
            self.last_error_code = *error_code;
            self.last_tick = now;
            self.consecutive_count = 1;
            return false;
        }
        if self.consecutive_count >= Self::MAX_CONSECUTIVE {
            return true;
        }
        self.consecutive_count += 1;
        false
    }
}

/// What the server knows for all reports.
pub(crate) struct Reporter {
    /// Whether new reports go to the SD card and not into the journal.
    pub is_redirected: bool,
    pub application_launch: Option<Tick>,
    #[doc(alias = "initial_launch_settings_completion_time")]
    pub initial_launch: Option<SteadyClockTimePoint>,
    pub applets: Applets,
    serial_number: [u8; SERIAL_NUMBER_SIZE],
    power_on: Tick,
    awake: Tick,
    throttle: Throttle,
}

impl Reporter {
    pub fn new(is_redirected: bool, throttle_time_span: TimeSpan) -> Self {
        let now = system_tick();
        let mut serial_number = [0; SERIAL_NUMBER_SIZE];
        copy_text(&mut serial_number, b"Unknown");
        Self {
            is_redirected,
            application_launch: None,
            initial_launch: None,
            applets: Applets::new(),
            serial_number,
            power_on: now,
            awake: now,
            throttle: Throttle {
                time_span: throttle_time_span,
                last_error_code: [0; ERROR_CODE_SIZE],
                consecutive_count: 0,
                last_tick: Tick(0),
            },
        }
    }

    pub fn set_serial_number(&mut self, serial_number: &[u8]) -> Result {
        if serial_number.len() > SERIAL_NUMBER_SIZE {
            return Err(erpt::INVALID_ARGUMENT);
        }
        self.serial_number.fill(0);
        self.serial_number[..serial_number.len()].copy_from_slice(serial_number);
        Ok(())
    }
}

/// A report that a program asks for.
#[derive(Clone, Copy)]
pub(crate) struct NewReport<'a> {
    pub report_type: ReportType,
    /// The error that the report is about, if the program tells it.
    pub error: Option<Error>,
    pub meta_data: Option<ReportMetaData>,
    pub attachments: &'a [AttachmentId],
    pub options: CreateReportOptions,
    /// The ID, if it is not a new one.
    pub id: Option<ReportId>,
}

impl NewReport<'_> {
    pub fn new(report_type: ReportType) -> Self {
        Self {
            report_type,
            error: None,
            meta_data: None,
            attachments: &[],
            options: CreateReportOptions::empty(),
            id: None,
        }
    }

    fn has_storage_info(&self) -> bool {
        target_firmware() >= TargetFirmware::V17_0_0
            && self.options.contains(CreateReportOptions::SUBMIT_FS_INFO)
    }
}

/// The clocks at the time of a report.
struct Timestamps {
    user: PosixTime,
    network: PosixTime,
}

impl State {
    /// Writes a report with an [`CategoryId::ERROR_INFO`] record and everything that programs have
    /// submitted.
    #[doc(alias = "CreateReport")]
    pub fn create_report(&mut self, report: &NewReport<'_>, record: ContextRecord) -> Result {
        let result = self.try_create_report(report, record);
        self.contexts.clear(CategoryId::ERROR_INFO);
        self.contexts.clear(CategoryId::ERROR_INFO_AUTO);
        self.contexts.clear(CategoryId::ERROR_INFO_DEFAULTS);
        if report.has_storage_info() {
            storage_info::clear(&mut self.contexts);
        }
        result
    }

    fn try_create_report(&mut self, report: &NewReport<'_>, record: ContextRecord) -> Result {
        let error_code = error_code(&record)?;
        let is_v22 = target_firmware() >= TargetFirmware::V22_0_0;
        let throttle = &mut self.reporter.throttle;
        if is_v22 && throttle.is_too_much(&record, report.report_type, &error_code) {
            return Ok(());
        }

        self.contexts.submit(defaults(&record)?)?;

        if is_v22 {
            let is_set = |id| record.field(id).is_some_and(FieldEntry::is_true);
            self.notifiable.push(
                report.report_type,
                &NotifiableError {
                    error_code: &error_code,
                    program_id: program_id(&record).unwrap_or_default(),
                    is_system_abort: is_set(FieldId::SYSTEM_ABORT_FLAG),
                    is_application_abort: is_set(FieldId::APPLICATION_ABORT_FLAG),
                },
            );
        }

        let id = match report.id {
            Some(id) => id,
            None => ReportId::new(self.platform.new_uuid()),
        };
        let times = Timestamps {
            user: self.platform.user_time()?,
            network: self.platform.network_time().unwrap_or_default(),
        };

        let auto_record = self.auto_record(report, id, &record, &times)?;
        self.contexts.submit(auto_record)?;
        self.contexts.submit(record)?;
        if let Ok(record) = resource_limits(&*self.platform) {
            self.contexts.submit(record)?;
        }
        if report.has_storage_info() {
            // The report is still useful without the rest of this.
            let _ = storage_info::submit(&mut self.contexts, self.platform.storages());
        }

        for &attachment in report.attachments {
            self.journal.set_owner(attachment, id)?;
        }
        self.create_report_file(report, id, &times)
    }

    /// Collects what the server knows itself about a report.
    #[doc(alias = "SubmitReportContexts")]
    fn auto_record(
        &self,
        report: &NewReport<'_>,
        id: ReportId,
        error_info: &ContextRecord,
        times: &Timestamps,
    ) -> Result<ContextRecord> {
        let firmware = target_firmware();
        let mut record =
            ContextRecord::with_data_size(CategoryId::ERROR_INFO_AUTO, AUTO_DATA_SIZE)?;
        if let Some(error) = report.error {
            add_error_context(&mut record, &*self.platform, error);
        }

        let now = system_tick();
        let clock_offset = match firmware >= TargetFirmware::V5_0_0 {
            true => self.platform.steady_clock_internal_offset()?.as_secs(),
            false => 0,
        };
        let steady_time = self.platform.steady_time_point()?;

        // A report without some of these is better than none, so nothing here is an error.
        let mut add_text = |field, text| {
            let _ = record.add_string(field, until_zero(text));
        };
        add_text(FieldId::OS_VERSION, &self.system_info.display_version);
        add_text(
            FieldId::PRIVATE_OS_VERSION,
            &self.system_info.private_os_version,
        );
        add_text(FieldId::SERIAL_NUMBER, &self.reporter.serial_number);
        let _ = record.add_string(FieldId::REPORT_IDENTIFIER, &uuid_text(id));

        let is_visible = report.report_type == ReportType::VISIBLE;
        let _ = record.add(FieldId::OCCURRENCE_TIMESTAMP, times.user.0);
        let _ = record.add(FieldId::OCCURRENCE_TIMESTAMP_NET, times.network.0);
        let _ = record.add(FieldId::REPORT_VISIBILITY_FLAG, is_visible);

        let mut add = |field, value: i64| {
            let _ = record.add(field, value);
        };
        add(FieldId::OCCURRENCE_TICK, now.0);
        add(FieldId::STEADY_CLOCK_INTERNAL_OFFSET, clock_offset);
        add(
            FieldId::STEADY_CLOCK_CURRENT_TIME_POINT_VALUE,
            steady_time.value,
        );
        add(
            FieldId::ELAPSED_TIME_SINCE_POWER_ON,
            seconds_between(self.reporter.power_on, now),
        );
        add(
            FieldId::ELAPSED_TIME_SINCE_LAST_AWAKE,
            seconds_between(self.reporter.awake, now),
        );
        if let Some(launch) = self.reporter.initial_launch
            && let Ok(seconds) = steady_time.seconds_since(&launch)
        {
            add(FieldId::ELAPSED_TIME_SINCE_INITIAL_LAUNCH, seconds);
        }
        let application_start = match firmware >= TargetFirmware::V21_0_0 {
            true => self.reporter.applets.application_start(),
            false => self.reporter.application_launch,
        };
        if let Some(start) = application_start {
            add(FieldId::APPLICATION_ALIVE_TIME, seconds_between(start, now));
        }
        let program_id = program_id(error_info).map(parse_program_id);
        let duration = program_id.and_then(|id| self.reporter.applets.active_duration(id));
        if let Some(duration) = duration {
            add(FieldId::APPLET_TOTAL_ACTIVE_TIME, duration.as_secs());
        }
        Ok(record)
    }

    fn create_report_file(
        &mut self,
        report: &NewReport<'_>,
        id: ReportId,
        times: &Timestamps,
    ) -> Result {
        let place = match self.reporter.is_redirected {
            true => Place::SdCard,
            false => Place::SaveData,
        };
        let path = report_path(id)?;
        let result = self.write_and_store_report(report, id, times, place);
        if result.is_err() {
            // The first error counts.
            let _ = self.files.delete(place, path.as_path());
        }
        result
    }

    fn write_and_store_report(
        &mut self,
        report: &NewReport<'_>,
        id: ReportId,
        times: &Timestamps,
        place: Place,
    ) -> Result {
        let path = report_path(id)?;
        write_contexts(
            &self.files,
            place,
            path.as_path(),
            &*self.platform,
            &self.contexts,
            self.public_key.as_ref(),
        )?;
        let size = self.files.size(place, path.as_path())?;
        match place {
            Place::SaveData => {
                let mut info = ReportInfo::default();
                info.report_type = report.report_type;
                info.id = id;
                info.meta_data = report.meta_data.unwrap_or_default();
                let has_attachment = !report.attachments.is_empty();
                info.flags.set(ReportFlags::HAS_ATTACHMENT, has_attachment);
                info.timestamp_user = times.user;
                info.timestamp_network = times.network;
                info.report_size = size;
                self.journal.store_report(&self.files, new_record(info)?)?;
            }
            // The journal does not know this report, so nobody could find the attachments.
            Place::SdCard => self.journal.delete_attachments(&self.files, id),
        }
        self.journal.commit(&self.files)
    }
}

#[doc(alias = "WriteContextsToReport")]
fn write_contexts(
    files: &Files,
    place: Place,
    path: ams_fs::Path<'_>,
    platform: &dyn Platform,
    contexts: &Contexts,
    public_key: Option<&PublicKey>,
) -> Result {
    files.write(place, path, FILE_BUFFER_SIZE, |writer| {
        let field_count = contexts.iter().map(|record| record.fields().len()).sum();
        let mut cipher = Cipher::new(writer, platform, field_count)?;
        for record in contexts.iter() {
            cipher.write_record(record)?;
        }
        cipher.finish(public_key)
    })
}

/// Returns the error code of a report with zeros after it.
#[doc(alias = "ValidateAndGetErrorCode")]
fn error_code(record: &ContextRecord) -> Result<[u8; ERROR_CODE_SIZE]> {
    if record.category() != CategoryId::ERROR_INFO {
        return Err(erpt::REQUIRED_CONTEXT_MISSING);
    }
    let field = record.field(FieldId::ERROR_CODE);
    let field = field.ok_or(erpt::REQUIRED_FIELD_MISSING)?;
    if field.field_type != FieldType::STRING {
        return Err(erpt::FIELD_TYPE_MISMATCH);
    }
    let text = record.array(field).unwrap_or_default();
    if text.len() > ERROR_CODE_SIZE {
        return Err(erpt::ARRAY_FIELD_TOO_LARGE);
    }
    let mut error_code = [0; ERROR_CODE_SIZE];
    copy_text(&mut error_code, text);
    Ok(error_code)
}

/// Returns the ID of the program with the error as text.
fn program_id(record: &ContextRecord) -> Option<&[u8]> {
    record.array(record.field(FieldId::PROGRAM_ID)?)
}

/// Reads the hexadecimal digits at the start of a text.
fn parse_program_id(text: &[u8]) -> ProgramId {
    let digits = text.iter().take(16);
    let digits = digits.map_while(|&byte| char::from(byte).to_digit(16));
    ProgramId(digits.fold(0, |value, digit| value << 4 | u64::from(digit)))
}

fn uuid_text(id: ReportId) -> [u8; ams_util::Uuid::STRING_LEN + 1] {
    use core::fmt::Write;

    let mut text = [0; ams_util::Uuid::STRING_LEN + 1];
    // The buffer has the right size.
    let _ = write!(crate::platform::TextWriter::new(&mut text), "{}", id.uuid());
    text
}

/// Returns values for flags that the program left out.
#[doc(alias = "SubmitReportDefaults")]
fn defaults(error_info: &ContextRecord) -> Result<ContextRecord> {
    let mut record = ContextRecord::new(CategoryId::ERROR_INFO_DEFAULTS)?;
    for (field, default) in [
        (FieldId::ABORT_FLAG, false),
        (FieldId::HAS_SYSLOG_FLAG, true),
    ] {
        if error_info.field(field).is_none() {
            record.add(field, default)?;
        }
    }
    Ok(record)
}

/// Adds what other services know about an error.
#[doc(alias = "SubmitErrorContext")]
fn add_error_context(record: &mut ContextRecord, platform: &dyn Platform, error: Error) {
    if target_firmware() < TargetFirmware::V11_0_0 {
        return;
    }
    let Some(descriptor) = ContextDescriptor::of(error) else {
        return;
    };
    let mut buffer = [0; 0x200];
    let Ok(context) = platform.error_context(descriptor, error, &mut buffer) else {
        return;
    };
    // The record is empty and has more memory than this needs.
    if context.total_size == 0 {
        return;
    }
    let _ = record.add(
        FieldId::ERROR_CONTEXT_TOTAL_SIZE,
        u64::from(context.total_size),
    );
    let Some(bytes) = buffer
        .get(..context.size as usize)
        .filter(|bytes| !bytes.is_empty())
    else {
        return;
    };
    let _ = record.add(FieldId::ERROR_CONTEXT_SIZE, u64::from(context.size));
    let _ = record.add_bytes(FieldId::ERROR_CONTEXT, bytes);
}

/// Returns the limits of the system and how close it came to them.
#[doc(alias = "SubmitResourceLimitContexts")]
fn resource_limits(platform: &dyn Platform) -> Result<ContextRecord> {
    let mut record = ContextRecord::new(CategoryId::RESOURCE_LIMIT_INFO)?;
    for (resource, limit_field, peak_field) in [
        (
            LimitableResource::PHYSICAL_MEMORY_MAX,
            FieldId::SYSTEM_PHYSICAL_MEMORY_LIMIT,
            FieldId::SYSTEM_PHYSICAL_MEMORY_PEAK,
        ),
        (
            LimitableResource::THREAD_COUNT_MAX,
            FieldId::SYSTEM_THREAD_COUNT_LIMIT,
            FieldId::SYSTEM_THREAD_COUNT_PEAK,
        ),
        (
            LimitableResource::EVENT_COUNT_MAX,
            FieldId::SYSTEM_EVENT_COUNT_LIMIT,
            FieldId::SYSTEM_EVENT_COUNT_PEAK,
        ),
        (
            LimitableResource::TRANSFER_MEMORY_COUNT_MAX,
            FieldId::SYSTEM_TRANSFER_MEMORY_COUNT_LIMIT,
            FieldId::SYSTEM_TRANSFER_MEMORY_COUNT_PEAK,
        ),
        (
            LimitableResource::SESSION_COUNT_MAX,
            FieldId::SYSTEM_SESSION_COUNT_LIMIT,
            FieldId::SYSTEM_SESSION_COUNT_PEAK,
        ),
    ] {
        let (limit, peak) = platform.resource_use(resource)?;
        record.add(limit_field, limit)?;
        record.add(peak_field, peak)?;
    }
    Ok(record)
}
