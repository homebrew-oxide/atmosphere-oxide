// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Starts the server and connects its parts.

use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_fs::{FileSystem, OpenDirectoryMode, Path};
use ams_os::sync::Mutex;
use ams_os::target_firmware;
use ams_os::{ClearMode, Event, SystemEvent};
use ams_psc::{PmModule, PmModuleId, PmState};
use ams_results::{Error, Result, erpt, err};
use ams_sf::{Object, ObjectPool, ServerManager, TargetFirmware};
use ams_sm::{ServiceManager, ServiceName};
use ams_util::{KIB, TimeSpan};

use crate::files::Files;
use crate::forced_shutdown::{self, ForcedShutdownContexts};
use crate::journal::Journal;
use crate::notifiable::NotifiableErrorCodes;
use crate::platform::until_zero;
use crate::record::Contexts;
use crate::reporter::{NewReport, Reporter};
use crate::service::{Attachment, Manager, Report};
use crate::{
    CategoryId, ContextRecord, FieldId, IContext, ISession, MAX_REPORTS, Platform, PublicKey,
    ReportType, SystemInfo,
};

const CONTEXT_SESSIONS: usize = 10;
const REPORT_SESSIONS: usize = 5;
const MAX_OBJECTS: usize = 2 * MAX_REPORTS + 5 + 2;

/// Serves the two services of [`ErrorReports`].
#[doc(alias = "ErrorReportServiceManager")]
pub type Server = ServerManager<2, { CONTEXT_SESSIONS + REPORT_SESSIONS }, 0, 64, MAX_OBJECTS>;

/// The number of files on the SD card from which on the server deletes all of them at its start.
#[doc(alias = "MinimumReportCountForCleanup")]
const MIN_REPORTS_FOR_CLEANUP: i64 = 1000;

/// How the server works.
#[derive(Clone, Debug)]
pub struct Config {
    pub system_info: SystemInfo,
    /// The serial number of the console with up to 24 bytes.
    #[doc(alias = "SetSerialNumber")]
    pub serial_number: Vec<u8>,
    /// Whether new reports go to the SD card, so that the system does not send them.
    #[doc(alias = "SetRedirectNewReportsToSdCard")]
    pub is_redirected_to_sd_card: bool,
    /// Whether the server deletes the reports on the SD card when there are too many.
    #[doc(alias = "SetEnabledAutomaticReportCleanup")]
    pub has_automatic_cleanup: bool,
    /// Since 22.0.0, at most five equal errors get a report in this time.
    #[doc(alias = "SetThrottleTimeSpan")]
    pub throttle_time_span: TimeSpan,
    /// The key for encrypted fields. Without it nobody can read them.
    pub public_key: Option<PublicKey>,
}

impl Config {
    /// Returns what Atmosphere uses when the settings do not say anything else.
    pub fn new(system_info: SystemInfo) -> Self {
        Self {
            system_info,
            serial_number: b"Unknown".to_vec(),
            is_redirected_to_sd_card: true,
            has_automatic_cleanup: true,
            throttle_time_span: TimeSpan::from_secs(3),
            public_key: None,
        }
    }
}

/// Everything that changes while the server runs.
pub(crate) struct State {
    owner: &'static ErrorReports,
    pub platform: Box<dyn Platform>,
    pub system_info: SystemInfo,
    pub public_key: Option<PublicKey>,
    pub files: Files,
    pub contexts: Contexts,
    pub journal: Journal,
    pub reporter: Reporter,
    pub notifiable: NotifiableErrorCodes,
    pub forced_shutdown: ForcedShutdownContexts,
}

/// The program makes the state on the stack of a thread, more than once if the compiler copies it.
const _: () = assert!(size_of::<State>() <= 4 * KIB);

impl State {
    #[doc(alias = "Initialize")]
    fn new(
        owner: &'static ErrorReports,
        platform: Box<dyn Platform>,
        config: &Config,
    ) -> Result<Self> {
        let storages = platform.storages();
        let sd_card = storages.open_report_directory()?;
        if config.has_automatic_cleanup {
            clean_directory(&*sd_card);
        }

        let mut journal = Journal::new();
        let mut files = Files {
            save_data: storages.open_save_data()?,
            sd_card,
            is_accessible: true,
        };
        // Older versions go on with what they could read.
        if journal.restore(&files, &*platform).is_err()
            && target_firmware() >= TargetFirmware::V21_0_0
        {
            let sd_card = files.sd_card;
            drop(files.save_data);
            storages.delete_save_data()?;
            files = Files {
                save_data: storages.open_save_data()?,
                sd_card,
                is_accessible: true,
            };
        }

        let mut reporter =
            Reporter::new(config.is_redirected_to_sd_card, config.throttle_time_span);
        reporter.set_serial_number(&config.serial_number)?;
        let mut state = Self {
            owner,
            platform,
            system_info: config.system_info,
            public_key: config.public_key,
            files,
            contexts: Contexts::new(),
            journal,
            reporter,
            notifiable: NotifiableErrorCodes::new(),
            forced_shutdown: ForcedShutdownContexts::new(),
        };

        let SystemInfo {
            product_model,
            region,
            ..
        } = &config.system_info;
        for (category, field, text) in [
            (
                CategoryId::PRODUCT_MODEL_INFO,
                FieldId::PRODUCT_MODEL,
                &product_model[..],
            ),
            (
                CategoryId::REGION_SETTING_INFO,
                FieldId::REGION_SETTING,
                &region[..],
            ),
        ] {
            let mut record = ContextRecord::new(category)?;
            record.add_string(field, until_zero(text))?;
            state.contexts.submit(record)?;
        }

        state.detect_forced_shutdown();
        Ok(state)
    }

    /// Makes a report if the console did not shut down.
    ///
    /// No error here keeps the server from starting.
    #[doc(alias = "InitializeForcedShutdownDetection")]
    fn detect_forced_shutdown(&mut self) {
        if forced_shutdown::is_detected(&self.files) {
            let _ = forced_shutdown::load(&self.files, &mut self.contexts);
            let _ = self.report_forced_shutdown();
            for category in forced_shutdown::CATEGORIES {
                self.contexts.clear(category);
            }
        }
        let _ = self.forced_shutdown.save(&self.files);
    }

    #[doc(alias = "CreateReportForForcedShutdown")]
    fn report_forced_shutdown(&mut self) -> Result {
        let error: Error = err::FORCED_SHUTDOWN_DETECTED;
        let mut record = ContextRecord::new(CategoryId::ERROR_INFO)?;
        record.add_string(FieldId::ERROR_CODE, error.to_string().as_bytes())?;
        self.create_report(&NewReport::new(ReportType::INVISIBLE), record)
    }
}

/// Deletes all reports on the SD card if there are many, or if nobody can tell how many there are.
fn clean_directory(sd_card: &dyn FileSystem) {
    let count = sd_card
        .open_directory(Path::ROOT, OpenDirectoryMode::ALL)
        .and_then(|directory| directory.entry_count());
    if count.unwrap_or(MIN_REPORTS_FOR_CLEANUP) >= MIN_REPORTS_FOR_CLEANUP {
        // The next start tries again.
        let _ = sd_card.clean_directory_recursively(Path::ROOT);
    }
}

/// The server for error reports, which has to be a `static`.
///
/// ```no_run
/// use ams_erpt::{Config, ErrorReports, Platform, Server};
/// use ams_sm::ServiceManager;
///
/// static REPORTS: ErrorReports = ErrorReports::new();
/// static SERVER: Server = Server::new();
///
/// fn serve(
///     platform: Box<dyn Platform>,
///     config: &Config,
///     services: &ServiceManager,
/// ) -> ams_results::Result {
///     REPORTS.start(platform, config)?;
///     REPORTS.register(&SERVER, services)?;
///     // Two other threads have to call `REPORTS.save_updates()` and
///     // `REPORTS.follow_power_state(services)`.
///     SERVER.run();
///     Ok(())
/// }
/// ```
pub struct ErrorReports {
    state: Mutex<Option<State>>,
    /// Signals changes for the next start after a forced shutdown.
    #[doc(alias = "GetForcedShutdownUpdateEvent")]
    pub(crate) update: Event,
    /// The events of all managers, for new reports.
    pub(crate) managers: Mutex<Vec<Arc<SystemEvent>>>,
    pub(crate) report_objects: ObjectPool<Report, MAX_OBJECTS>,
    pub(crate) attachment_objects: ObjectPool<Attachment, MAX_OBJECTS>,
    pub(crate) manager_objects: ObjectPool<Manager, MAX_OBJECTS>,
}

impl ErrorReports {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(None),
            update: Event::new(false, ClearMode::Manual),
            managers: Mutex::new(Vec::new()),
            report_objects: ObjectPool::new(),
            attachment_objects: ObjectPool::new(),
            manager_objects: ObjectPool::new(),
        }
    }

    /// Reads the journal and makes a report if the console did not shut down.
    #[doc(alias("Initialize", "InitializeAndStartService"))]
    pub fn start(&'static self, platform: Box<dyn Platform>, config: &Config) -> Result {
        let state = State::new(self, platform, config)?;
        *self.state.lock() = Some(state);
        Ok(())
    }

    /// Calls `f` with the state, or returns an error before [`Self::start`].
    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut State) -> Result<R>) -> Result<R> {
        f(self.state.lock().as_mut().ok_or(erpt::NOT_INITIALIZED)?)
    }

    /// Returns the `static` that this is, for objects that need it.
    pub(crate) fn owner(&self) -> Result<&'static Self> {
        self.with(|state| Ok(state.owner))
    }

    /// Registers `erpt:c` and `erpt:r`.
    #[doc(alias = "InitializeService")]
    pub fn register(&'static self, server: &Server, services: &ServiceManager) -> Result {
        const CONTEXT: ServiceName = ServiceName::new("erpt:c");
        const REPORT: ServiceName = ServiceName::new("erpt:r");
        let port = services.register_service(CONTEXT, CONTEXT_SESSIONS as u32, false)?;
        server.register_object(port, self.context());
        let port = services.register_service(REPORT, REPORT_SESSIONS as u32, false)?;
        server.register_object(port, self.session());
        Ok(())
    }

    /// Returns the object for `erpt:c`.
    pub fn context(&'static self) -> Object<dyn IContext> {
        Object::from_static(self)
    }

    /// Returns the object for `erpt:r`.
    pub fn session(&'static self) -> Object<dyn ISession> {
        Object::from_static(self)
    }

    /// Waits for changes that the next start should know after a forced shutdown, and saves them.
    #[doc(alias = "Wait")]
    pub fn save_updates(&self) -> ! {
        loop {
            self.update.wait();
            self.save_update();
        }
    }

    /// Saves changes for the next start, and returns whether there were any.
    #[doc(alias = "SaveForcedShutdownContext")]
    pub fn save_update(&self) -> bool {
        if !self.update.try_wait() {
            return false;
        }
        self.update.clear();
        // The next change tries again.
        let _ = self.with(|state| state.forced_shutdown.save(&state.files));
        true
    }

    /// Follows the power state of the console. A thread has to do this while the server runs.
    ///
    /// Only returns if the service for power states fails.
    #[doc(alias = "SetupAndLoopProcess")]
    pub fn follow_power_state(&self, services: &ServiceManager) -> Result {
        let dependencies = [PmModuleId::FS];
        let module = PmModule::open(services, PmModuleId::ERPT, &dependencies, ClearMode::Manual)?;
        loop {
            module.event().wait();
            module.event().clear();
            if let Ok((state, _)) = module.request() {
                self.change_power_state(state)?;
                module.acknowledge(state)?;
            }
        }
    }

    /// Prepares for a power state. The server only uses files while the console is awake.
    #[doc(alias("EnableFsAccess", "FinalizeForcedShutdownDetection"))]
    pub fn change_power_state(&self, power_state: PmState) -> Result {
        self.with(|state| {
            match power_state {
                PmState::FULL_AWAKE | PmState::MINIMUM_AWAKE => state.files.is_accessible = true,
                PmState::SHUTDOWN_READY => {
                    // Without this file the next start makes a report.
                    let _ = forced_shutdown::finish(&state.files);
                    state.files.is_accessible = false;
                }
                PmState::SLEEP_READY => state.files.is_accessible = false,
                _ => {}
            }
            Ok(())
        })
    }

    /// Tells all clients that there is a new report.
    #[doc(alias = "NotifyAll")]
    pub(crate) fn notify_all(&self) {
        for event in self.managers.lock().iter() {
            event.signal();
        }
    }
}

impl Default for ErrorReports {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for ErrorReports {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ErrorReports").finish_non_exhaustive()
    }
}
