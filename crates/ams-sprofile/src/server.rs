// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The profiles in the save data.

use alloc::boxed::Box;
use core::fmt;

use ams_crypto::constant_time_eq;
use ams_fs::{
    CreateOption, DirectoryEntryType, FileSystem, OpenMode, PathBuf, ReadOption, WriteOption,
};
use ams_os::sync::Mutex;
use ams_os::target_firmware;
use ams_results::{Result, fs, sprofile};
use ams_sf::{Object, ObjectPool, ServerManager, TargetFirmware};
use ams_sm::{ServiceManager, ServiceName};
use bytemuck::allocation::try_zeroed_box;
use bytemuck::{NoUninit, Pod, bytes_of, bytes_of_mut};

use crate::importer::Import;
use crate::observer::{MAX_OBSERVERS, Observer, Observers};
use crate::save_data::SaveData;
use crate::service::{Getter, Importer};
use crate::types::{
    FORMAT_VERSION, HashKey, MetadataPayload, ProfileData, ProfileDataEntry, ProfileMetadata,
    ProfilePayload, ValueType,
};
use crate::{IServiceGetter, ISprofileServiceForBgAgent, ISprofileServiceForSystemProcess};

/// The service for the program that downloads profiles.
pub const BG_AGENT_SERVICE_NAME: ServiceName = ServiceName::new("sprof:bg");
/// The service for programs that use profiles.
pub const SYSTEM_PROCESS_SERVICE_NAME: ServiceName = ServiceName::new("sprof:sp");

const BG_AGENT_SESSIONS: usize = 2;
const SYSTEM_PROCESS_SESSIONS: usize = 10;
const MAX_SESSIONS: usize = BG_AGENT_SESSIONS + SYSTEM_PROCESS_SESSIONS;
const MAX_DOMAIN_OBJECTS: usize = 16;

/// Serves the two services of [`Profiles`].
pub type Server = ServerManager<2, MAX_SESSIONS, 0, MAX_SESSIONS, MAX_DOMAIN_OBJECTS>;

/// The two sets of files in the save data.
#[derive(Clone, Copy)]
enum Directory {
    /// The profiles for the readers.
    Primary,
    /// The files of an import that has no commit yet.
    Temporary,
}

impl Directory {
    const fn name(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Temporary => "temp",
        }
    }

    fn metadata(self) -> Result<PathBuf> {
        PathBuf::fixed(format_args!("/{}/metadata", self.name()))
    }

    fn profile(self, profile: HashKey) -> Result<PathBuf> {
        PathBuf::fixed(format_args!("/{}/profiles/{profile}", self.name()))
    }

    #[doc(alias("EnsurePrimaryDirectories", "EnsureTemporaryDirectories"))]
    fn ensure(self, file_system: &dyn FileSystem) -> Result {
        for path in [
            PathBuf::fixed(format_args!("/{}", self.name()))?,
            PathBuf::fixed(format_args!("/{}/profiles", self.name()))?,
        ] {
            match file_system.create_directory(path.as_path()) {
                Err(error) if error.code() == fs::PATH_ALREADY_EXISTS => {}
                result => result?,
            }
        }
        Ok(())
    }
}

/// Reads a file that has exactly the size of a structure.
fn read_file<T: Pod>(file_system: &dyn FileSystem, path: &PathBuf) -> Result<Box<T>> {
    let file = file_system.open_file(path.as_path(), OpenMode::READ)?;
    let mut contents: Box<T> = try_zeroed_box().map_err(|_| sprofile::ALLOCATION_FAILED)?;
    let size = file.read(0, bytes_of_mut(&mut *contents), ReadOption::empty())?;
    if size != size_of::<T>() {
        return Err(fs::OUT_OF_RANGE);
    }
    Ok(contents)
}

fn write_file<T: NoUninit>(file_system: &dyn FileSystem, path: &PathBuf, contents: &T) -> Result {
    let size = size_of::<T>() as i64;
    match file_system.create_file(path.as_path(), size, CreateOption::empty()) {
        Err(error) if error.code() == fs::PATH_ALREADY_EXISTS => {}
        result => result?,
    }
    let file = file_system.open_file(path.as_path(), OpenMode::WRITE)?;
    file.set_size(size)?;
    file.write(0, bytes_of(contents), WriteOption::FLUSH)
}

fn delete_file(file_system: &dyn FileSystem, path: &PathBuf) -> Result {
    match file_system.delete_file(path.as_path()) {
        Err(error) if error.code() == fs::PATH_NOT_FOUND => Ok(()),
        result => result,
    }
}

fn move_file(file_system: &dyn FileSystem, source: &PathBuf, target: &PathBuf) -> Result {
    // The old file has to stay if there is nothing to replace it.
    if file_system.entry_type(source.as_path())? != DirectoryEntryType::FILE {
        return Err(fs::PATH_NOT_FOUND);
    }
    delete_file(file_system, target)?;
    file_system.rename_file(source.as_path(), target.as_path())
}

/// Everything that changes while the server runs.
struct State {
    owner: Option<&'static Profiles>,
    is_debug_mode: bool,
    /// The save data, or nothing if it did not open.
    file_system: Option<Box<dyn FileSystem>>,
    import: Option<Import>,
    #[doc(alias = "m_profile_metadata")]
    metadata: Option<Box<ProfileMetadata>>,
    /// The profile that a client has read last.
    #[doc(alias("m_service_profile", "ServiceProfile"))]
    profile: Option<(HashKey, Box<ProfileData>)>,
}

impl State {
    fn file_system(&self) -> Result<&dyn FileSystem> {
        self.file_system.as_deref().ok_or(fs::NOT_MOUNTED)
    }

    #[doc(alias = "LoadPrimaryMetadataImpl")]
    fn metadata(&mut self) -> Result<&ProfileMetadata> {
        let metadata = match self.metadata.take() {
            Some(metadata) => metadata,
            None => read_file(self.file_system()?, &Directory::Primary.metadata()?)?,
        };
        Ok(self.metadata.insert(metadata))
    }

    #[doc(alias = "LoadProfile")]
    fn profile(&mut self, name: HashKey) -> Result<&ProfileData> {
        let data = match self.profile.take() {
            Some((loaded, data)) if loaded == name => data,
            // This frees the old profile first.
            _ => read_file(self.file_system()?, &Directory::Primary.profile(name)?)?,
        };
        Ok(&self.profile.insert((name, data)).1)
    }

    /// Moves the imported files to the primary directory.
    fn commit(&mut self) -> Result {
        let import = self.import.as_ref().ok_or(sprofile::INVALID_STATE)?;
        if !import.is_complete() {
            return Err(sprofile::INVALID_STATE);
        }

        let file_system = self.file_system()?;
        let (source, target) = (Directory::Temporary, Directory::Primary);
        target.ensure(file_system)?;
        move_file(file_system, &source.metadata()?, &target.metadata()?)?;
        for importing in import.profiles().iter().filter(|profile| profile.is_new) {
            let profile = importing.profile;
            move_file(
                file_system,
                &source.profile(profile)?,
                &target.profile(profile)?,
            )?;
        }
        for profile in import.orphans() {
            delete_file(file_system, &target.profile(profile)?)?;
        }
        file_system.commit()
    }

    /// Ends an import. Opening the save data again drops everything without a commit.
    #[doc(alias = "CloseProfileImporterImpl")]
    fn close_import(&mut self, save_data: &dyn SaveData) {
        if self.import.take().is_some() {
            self.file_system = None;
            self.file_system = save_data.open().ok();
        }
    }
}

/// The server for profiles, which has to be a `static`.
///
/// ```no_run
/// use ams_sm::ServiceManager;
/// use ams_sprofile::{Profiles, Server, SystemSaveData};
///
/// static PROFILES: Profiles = Profiles::new(&SystemSaveData);
/// static SERVER: Server = Server::new();
///
/// fn serve(services: &ServiceManager, is_debug_mode: bool) -> ams_results::Result {
///     PROFILES.start(is_debug_mode);
///     PROFILES.register(&SERVER, services)?;
///     SERVER.run();
///     Ok(())
/// }
/// ```
#[doc(alias("ProfileManager", "ServiceForBgAgent", "ServiceForSystemProcess"))]
#[doc(alias("ProfileReaderImpl", "ProfileControllerForDebugImpl"))]
pub struct Profiles {
    save_data: &'static dyn SaveData,
    state: Mutex<State>,
    pub(crate) observers: Observers,
    pub(crate) observer_objects: ObjectPool<Observer, MAX_OBSERVERS>,
    pub(crate) importer_objects: ObjectPool<Importer, { MAX_SESSIONS + MAX_DOMAIN_OBJECTS }>,
    getters: ObjectPool<Getter, 2>,
}

impl Profiles {
    pub const fn new(save_data: &'static dyn SaveData) -> Self {
        Self {
            save_data,
            state: Mutex::new(State {
                owner: None,
                is_debug_mode: false,
                file_system: None,
                import: None,
                metadata: None,
                profile: None,
            }),
            observers: Observers::new(),
            observer_objects: ObjectPool::new(),
            importer_objects: ObjectPool::new(),
            getters: ObjectPool::new(),
        }
    }

    /// Opens the save data. The server also works without it, but then has no profiles.
    ///
    /// The debug mode is a setting of the console.
    #[doc(alias("Initialize", "InitializeSaveData"))]
    pub fn start(&'static self, is_debug_mode: bool) {
        let mut state = self.state.lock();
        state.owner = Some(self);
        state.is_debug_mode = is_debug_mode;
        state.file_system = self
            .save_data
            .create()
            .and_then(|()| self.save_data.open())
            .ok();
    }

    /// Registers `sprof:bg` and `sprof:sp`.
    #[doc(alias = "StartIpcServer")]
    pub fn register(&'static self, server: &Server, services: &ServiceManager) -> Result {
        let has_getters = target_firmware() >= TargetFirmware::V14_0_0;
        let sessions = BG_AGENT_SESSIONS as u32;
        let port = services.register_service(BG_AGENT_SERVICE_NAME, sessions, false)?;
        if has_getters {
            server.register_object(port, self.getter(true)?);
        } else {
            server.register_object(port, self.bg_agent());
        }

        let sessions = SYSTEM_PROCESS_SESSIONS as u32;
        let port = services.register_service(SYSTEM_PROCESS_SERVICE_NAME, sessions, false)?;
        if has_getters {
            server.register_object(port, self.getter(false)?);
        } else {
            server.register_object(port, self.system_process());
        }
        Ok(())
    }

    /// Returns the object for `sprof:bg` before 14.0.0.
    pub fn bg_agent(&'static self) -> Object<dyn ISprofileServiceForBgAgent> {
        Object::from_static(self)
    }

    /// Returns the object for `sprof:sp` before 14.0.0.
    pub fn system_process(&'static self) -> Object<dyn ISprofileServiceForSystemProcess> {
        Object::from_static(self)
    }

    /// Returns the object for `sprof:bg` or `sprof:sp` since 14.0.0.
    ///
    /// Only the one for `sprof:bg` opens both services.
    pub fn getter(&'static self, is_for_bg_agent: bool) -> Result<Object<dyn IServiceGetter>> {
        let getter = Getter {
            profiles: self,
            is_for_bg_agent,
        };
        let object = self.getters.insert(getter);
        object.ok_or(sprofile::ALLOCATION_FAILED)
    }

    pub(crate) fn owner(&self) -> Result<&'static Self> {
        self.state.lock().owner.ok_or(sprofile::INVALID_STATE)
    }

    pub(crate) fn is_debug_mode(&self) -> bool {
        self.state.lock().is_debug_mode
    }

    /// Deletes all profiles.
    pub(crate) fn reset_save_data(&self) -> Result {
        let mut state = self.state.lock();
        state.file_system = None;
        self.save_data.delete()?;
        state.metadata = None;
        state.profile = None;
        self.save_data.create()?;
        state.file_system = Some(self.save_data.open()?);
        Ok(())
    }

    #[doc(alias = "OpenProfileImporter")]
    pub(crate) fn open_import(&self) -> Result {
        let mut state = self.state.lock();
        if state.import.is_some() {
            return Err(sprofile::INVALID_STATE);
        }
        // There is no metadata before the first import.
        let metadata = state.metadata().ok().map(|metadata| Box::new(*metadata));
        state.import = Some(Import::new(metadata));
        Ok(())
    }

    #[doc(alias = "CloseProfileImporter")]
    pub(crate) fn close_import(&self) {
        self.state.lock().close_import(self.save_data);
    }

    pub(crate) fn import_metadata(&self, payload: &MetadataPayload) -> Result {
        let mut state = self.state.lock();
        let import = state.import.as_ref().ok_or(sprofile::INVALID_STATE)?;
        if import.has_metadata() {
            return Err(sprofile::INVALID_STATE);
        }
        if payload.header.version != FORMAT_VERSION {
            return Err(sprofile::INVALID_METADATA_VERSION);
        }
        if !constant_time_eq(&payload.compute_hash(), &payload.hash) {
            return Err(sprofile::INVALID_METADATA_HASH);
        }

        let file_system = state.file_system()?;
        Directory::Temporary.ensure(file_system)?;
        let path = Directory::Temporary.metadata()?;
        write_file(file_system, &path, &payload.metadata)?;
        if let Some(import) = &mut state.import {
            import.import_metadata(&payload.metadata);
        }
        Ok(())
    }

    pub(crate) fn import_profile(&self, payload: &ProfilePayload) -> Result {
        if target_firmware() >= TargetFirmware::V23_0_0 {
            return Err(sprofile::NOT_IMPLEMENTED);
        }
        let mut state = self.state.lock();
        let import = state.import.as_ref().ok_or(sprofile::INVALID_STATE)?;
        if payload.header.version != FORMAT_VERSION {
            return Err(sprofile::INVALID_DATA_VERSION);
        }
        if !constant_time_eq(&payload.compute_hash(), &payload.hash) {
            return Err(sprofile::INVALID_DATA_HASH);
        }

        let profile = payload.header.profile;
        if import.has_profile(profile, payload.header.revision) {
            return Ok(());
        }
        if !import.is_missing(profile) {
            return Err(sprofile::INVALID_STATE);
        }

        let file_system = state.file_system()?;
        Directory::Temporary.ensure(file_system)?;
        let path = Directory::Temporary.profile(profile)?;
        write_file(file_system, &path, &payload.data)?;
        if let Some(import) = &mut state.import {
            import.mark_as_imported(profile);
        }
        Ok(())
    }

    /// Makes the imported profiles visible, or drops them if this fails.
    pub(crate) fn commit(&self) -> Result {
        let mut state = self.state.lock();
        if let Err(error) = state.commit() {
            state.close_import(self.save_data);
            return Err(error);
        }

        let import = state.import.take();
        let profiles = import.as_ref().map(Import::profiles).unwrap_or_default();
        state.profile = None;
        state.metadata = None;
        for new in profiles.iter().filter(|profile| profile.is_new) {
            self.observers.notify(new.profile);
        }
        Ok(())
    }

    /// Returns a value of the metadata, or nothing if there is no metadata.
    #[doc(alias = "LoadPrimaryMetadata")]
    pub(crate) fn with_metadata<R>(
        &self,
        f: impl FnOnce(Option<&ProfileMetadata>) -> R,
    ) -> Result<R> {
        match self.state.lock().metadata() {
            Ok(metadata) => Ok(f(Some(metadata))),
            Err(error) if error.code() == fs::PATH_NOT_FOUND => Ok(f(None)),
            Err(error) => Err(error),
        }
    }

    #[doc(alias = "GetDataEntry")]
    pub(crate) fn entry(&self, profile: HashKey, key: HashKey) -> Result<ProfileDataEntry> {
        let mut state = self.state.lock();
        let data = state
            .profile(profile)
            .map_err(|_| sprofile::KEY_NOT_FOUND)?;
        let mut entries = data.entries().iter();
        let entry = entries.find(|entry| entry.key == key);
        entry.copied().ok_or(sprofile::KEY_NOT_FOUND)
    }

    /// Returns the bits of a value that has to have a type.
    pub(crate) fn value(
        &self,
        profile: HashKey,
        key: HashKey,
        value_type: ValueType,
    ) -> Result<u64> {
        let entry = self.entry(profile, key)?;
        if entry.value_type != value_type {
            return Err(sprofile::INVALID_DATA_TYPE);
        }
        Ok(entry.value)
    }
}

impl fmt::Debug for Profiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Profiles").finish_non_exhaustive()
    }
}
