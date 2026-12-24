// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Writes logs to files on the SD card.

use alloc::boxed::Box;

use ams_fs::{
    CreateOption, EventNotifier, FileSystem, OpenMode, Path, PathBuf, PathFlags, WriteOption,
};
use ams_os::{ClearMode, SystemEvent, expect_success, thread};
use ams_results::{Result, fs};
use ams_time::{CalendarTime, PosixTime};
use ams_util::TimeSpan;
use bytemuck::{Pod, Zeroable};

use crate::{Config, Platform};

const FILE_EXTENSION: &str = "nxbinlog";

/// How many files can have the same time in their name.
#[doc(alias = "MaximumLogIndex")]
const MAX_FILE_INDEX: u32 = 99;

/// The start of a file with logs. The rest of the file has packets.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct LogFileHeader {
    magic: [u8; 4],
    version: u8,
    reserved: [u8; 3],
}

const FILE_HEADER: LogFileHeader = LogFileHeader {
    magic: *b"hphp",
    version: 1,
    reserved: [0; 3],
};

const _: () = assert!(size_of::<LogFileHeader>() == 8);

/// Returns the time of the user, or zero if nobody has set it.
#[derive(Debug, Default)]
pub(crate) struct UserTime {
    /// Whether nobody had set the time the last time that this waited for it.
    is_invalid: bool,
}

impl UserTime {
    /// Waits some seconds for the time to be set, but only once.
    #[doc(alias = "GetCurrentTime")]
    pub fn get(&mut self, platform: &dyn Platform) -> PosixTime {
        for seconds in [1, 2, 4, 8] {
            match platform.user_time() {
                Ok(time) if time.0 > 0 => return time,
                Ok(_) if !self.is_invalid => thread::sleep(TimeSpan::from_secs(seconds)),
                _ => return PosixTime(0),
            }
        }
        self.is_invalid = true;
        PosixTime(0)
    }
}

/// Follows whether there is an SD card.
pub(crate) struct Detection {
    pub event: SystemEvent,
    pub is_inserted: bool,
    /// The service signals the event as long as this is open.
    _notifier: Box<dyn EventNotifier>,
}

impl Detection {
    #[doc(alias = "EnsureSdCardDetectionEventInitialized")]
    pub fn new(platform: &dyn Platform) -> Self {
        let notifier = expect_success(platform.sd_card_notifier());
        Self {
            event: expect_success(notifier.bind_event(ClearMode::Manual)),
            is_inserted: platform.is_sd_card_inserted(),
            _notifier: notifier,
        }
    }

    /// Returns whether a card came or went since the last call.
    #[doc(alias = "GetSdCardStatus")]
    pub fn update(&mut self, platform: &dyn Platform) -> bool {
        let is_changed = self.event.try_wait();
        if is_changed {
            self.event.clear();
            self.is_inserted = platform.is_sd_card_inserted();
        }
        is_changed
    }
}

struct LogFile {
    file_system: Box<dyn FileSystem>,
    path: PathBuf,
    offset: i64,
}

impl LogFile {
    /// Makes a file with the time in its name.
    fn create(file_system: Box<dyn FileSystem>, config: &Config, time: PosixTime) -> Result<Self> {
        let directory = [b"/", &config.sd_card_directory[..]].concat();
        let directory = PathBuf::new(&directory, PathFlags::empty())?;
        ensure_directory(&*file_system, directory.as_path())?;
        let path = create_file(&*file_system, directory.as_path(), config, time)?;
        let mut file = Self {
            file_system,
            path,
            offset: 0,
        };
        file.write(bytemuck::bytes_of(&FILE_HEADER))?;
        Ok(file)
    }

    #[doc(alias = "WriteLogFileBody")]
    fn write(&mut self, data: &[u8]) -> Result {
        let mode = OpenMode::WRITE | OpenMode::ALLOW_APPEND;
        let file = self.file_system.open_file(self.path.as_path(), mode)?;
        file.write(self.offset, data, WriteOption::FLUSH)?;
        self.offset += data.len() as i64;
        Ok(())
    }
}

/// Makes a directory and the ones above it.
#[doc(alias = "EnsureLogDirectory")]
fn ensure_directory(file_system: &dyn FileSystem, path: Path<'_>) -> Result {
    for path in path.prefixes().filter(|&path| path != Path::ROOT) {
        match file_system.create_directory(path) {
            Err(error) if error != fs::PATH_ALREADY_EXISTS => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// Makes an empty file with a name that no other file has, and returns its path.
#[doc(alias("GenerateLogFile", "MakeLogFilePathWithoutExtension"))]
fn create_file(
    file_system: &dyn FileSystem,
    directory: Path<'_>,
    config: &Config,
    time: PosixTime,
) -> Result<PathBuf> {
    let CalendarTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
        ..
    } = CalendarTime::from_posix_utc(time);
    let serial_number = &config.serial_number;
    for index in 1..=MAX_FILE_INDEX {
        let name = format_args!(
            "/{serial_number}_{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}"
        );
        let name = match index {
            1 => PathBuf::fixed(format_args!("{name}.{FILE_EXTENSION}"))?,
            _ => PathBuf::fixed(format_args!("{name}_{index}.{FILE_EXTENSION}"))?,
        };
        let path = directory.join(name.as_path())?;
        match file_system.create_file(path.as_path(), 0, CreateOption::empty()) {
            Ok(()) => return Ok(path),
            Err(fs::PATH_ALREADY_EXISTS) => {}
            Err(error) => return Err(error),
        }
    }
    Err(fs::PATH_ALREADY_EXISTS)
}

/// Writes logs to the SD card, and starts a new file for each card.
#[derive(Default)]
pub(crate) struct SdCardLogger {
    detection: Option<Detection>,
    /// Whether the card had an error. Then only another card helps.
    #[doc(alias = "m_is_sd_card_status_unknown")]
    is_broken: bool,
    /// The file, as long as there were no errors.
    file: Option<LogFile>,
}

impl SdCardLogger {
    /// Writes data and returns whether this worked.
    pub fn write(
        &mut self,
        data: &[u8],
        config: &Config,
        platform: &dyn Platform,
        time: &mut UserTime,
    ) -> bool {
        let mut file = match self.file.take() {
            Some(file) => file,
            None => match self.open(config, platform, time) {
                Some(file) => file,
                None => return false,
            },
        };
        if file.write(data).is_err() {
            self.is_broken = true;
            return false;
        }
        self.file = Some(file);
        true
    }

    #[doc(alias = "Initialize")]
    fn open(
        &mut self,
        config: &Config,
        platform: &dyn Platform,
        time: &mut UserTime,
    ) -> Option<LogFile> {
        let detection = self
            .detection
            .get_or_insert_with(|| Detection::new(platform));
        if detection.update(platform) {
            self.is_broken = false;
        }
        if !detection.is_inserted || self.is_broken {
            return None;
        }
        let file_system = platform.open_sd_card().ok()?;
        let file = LogFile::create(file_system, config, time.get(platform));
        self.is_broken = file.is_err();
        file.ok()
    }
}
