// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_fs::{FileSystem, SaveDataFlags, SaveDataSpaceId};
use ams_ncm_types::SystemDataId;
use ams_os::{ClearMode, Mutex, TimerEvent, expect_success};
use ams_results::Result;
use ams_settings::{SettingsItemKey, SettingsName};
use ams_smc::HardwareType;
use ams_util::TimeSpan;

use crate::Console;
use crate::data::{SystemDataFile, read_all_bytes};
use crate::map::{Item, Map, Selection};
use crate::save_data::{SystemSaveData, SystemSaveDataInfo};

const SAVE_DATA: SystemSaveDataInfo = SystemSaveDataInfo {
    space_id: SaveDataSpaceId::SYSTEM,
    id: 0x8000_0000_0000_0051,
    size: 544 * 1024,
    journal_size: 544 * 1024,
    flags: SaveDataFlags::KEEP_AFTER_REFURBISHMENT
        .union(SaveDataFlags::KEEP_AFTER_RESETTING_SYSTEM_SAVE_DATA),
};

/// Changes that follow each other within this time become one write.
#[doc(alias = "LazyWriterDelayMilliSeconds")]
const WRITE_DELAY: TimeSpan = TimeSpan::from_millis(500);

/// The values of all settings for developers.
pub struct KeyValueStore<C> {
    console: C,
    state: Mutex<State>,
    /// Runs while there are changes that are not in the save data.
    timer: TimerEvent,
}

struct State {
    map: Map,
    is_loaded: bool,
    firmware_debug: Option<Arc<dyn FileSystem>>,
    platform_config: Option<Arc<dyn FileSystem>>,
    save_data: Option<SystemSaveData>,
}

/// Goes through the keys of a group.
#[derive(Clone, Debug)]
#[doc(alias = "KeyValueStoreKeyIterator")]
pub struct KeyIterator {
    name: Vec<u8>,
    /// The size of the name of the group and the separator.
    header_size: usize,
}

impl KeyIterator {
    /// Returns the key, of which only [`SettingsItemKey::MAX_LENGTH`] bytes count.
    #[doc(alias("GetKeyValueStoreKeyIteratorKey", "GetKeyValueStoreKeyIteratorKeySize"))]
    pub fn key(&self) -> &[u8] {
        let key = &self.name[self.header_size..];
        &key[..key.len().min(SettingsItemKey::MAX_LENGTH)]
    }
}

impl<C> fmt::Debug for KeyValueStore<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyValueStore").finish_non_exhaustive()
    }
}

impl<C: Console> KeyValueStore<C> {
    pub const fn new(console: C) -> Self {
        Self {
            console,
            state: Mutex::new(State {
                map: Map::new(),
                is_loaded: false,
                firmware_debug: None,
                platform_config: None,
                save_data: None,
            }),
            timer: TimerEvent::new(ClearMode::Auto),
        }
    }

    /// Calls a function with the state after the values are there.
    fn with_state<T>(&self, run: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let mut state = self.state.lock();
        if !state.is_loaded {
            state.load(&self.console)?;
            state.is_loaded = true;
        }
        run(&mut state)
    }

    /// The same as [`with_state`](Self::with_state), but the values can be missing.
    #[doc(alias = "GetKeyValueStoreMapForciblyForDebug")]
    fn with_state_forced<T>(&self, run: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let mut state = self.state.lock();
        if !state.is_loaded {
            let _ = state.load(&self.console);
            state.is_loaded = true;
        }
        run(&mut state)
    }

    /// Copies as much of a value as fits into the buffer. Returns the size of that part.
    #[doc(alias = "GetValue")]
    pub fn value(
        &self,
        name: &SettingsName,
        key: &SettingsItemKey,
        buffer: &mut [u8],
    ) -> Result<usize> {
        self.with_state(|state| {
            let value = state.map.get(name, key)?.current();
            let size = value.len().min(buffer.len());
            buffer[..size].copy_from_slice(&value[..size]);
            Ok(size)
        })
    }

    #[doc(alias = "GetValueSize")]
    pub fn value_size(&self, name: &SettingsName, key: &SettingsItemKey) -> Result<usize> {
        self.with_state(|state| Ok(state.map.get(name, key)?.current().len()))
    }

    /// Changes a setting that has a default. If the save data is not there, the value stays.
    #[doc(alias = "SetValue")]
    pub fn set_value(&self, name: &SettingsName, key: &SettingsItemKey, value: &[u8]) -> Result {
        self.replace(name, key, Some(value))
    }

    /// Makes a value the default. If the save data is not there, the value stays.
    #[doc(alias = "ResetValue")]
    pub fn reset_value(&self, name: &SettingsName, key: &SettingsItemKey) -> Result {
        self.replace(name, key, None)
    }

    fn replace(&self, name: &SettingsName, key: &SettingsItemKey, new: Option<&[u8]>) -> Result {
        self.with_state(|state| {
            let Some(change) = state.map.replace(name, key, new)? else {
                return Ok(());
            };
            let result = self.save(state);
            if result.is_err() {
                state.map.undo(change);
            }
            result
        })
    }

    /// Starts with the first key of a group.
    #[doc(alias = "CreateKeyIterator")]
    pub fn key_iterator(&self, name: &SettingsName) -> Result<KeyIterator> {
        self.with_state(|state| {
            Ok(KeyIterator {
                name: state.map.first_name(name)?.to_vec(),
                header_size: name.as_bytes().len() + 1,
            })
        })
    }

    /// Goes to the next key, or returns
    /// [`STOP_ITERATION`](ams_results::settings::STOP_ITERATION) after the last one.
    #[doc(alias = "AdvanceKeyValueStoreKeyIterator")]
    pub fn advance(&self, iterator: &mut KeyIterator) -> Result {
        self.with_state(|state| {
            let next = state.map.next_name(&iterator.name, iterator.header_size)?;
            iterator.name = next.to_vec();
            Ok(())
        })
    }

    /// Adds or replaces settings until the store loads again.
    #[doc(alias = "AddKeyValueStoreItemForDebug")]
    pub fn add_items(&self, items: &[Item<'_>]) -> Result {
        self.with_state_forced(|state| items.iter().try_for_each(|item| state.map.add(item)))
    }

    #[doc(alias = "GetKeyValueStoreItemCountForDebug")]
    pub fn item_count(&self) -> Result<usize> {
        self.with_state(|state| Ok(state.map.len()))
    }

    /// Calls a function with every setting in the order of the names.
    #[doc(alias = "GetKeyValueStoreItemForDebug")]
    pub fn for_each_item(&self, run: impl FnMut(Item<'_>)) -> Result {
        self.with_state(|state| {
            state.map.items().for_each(run);
            Ok(())
        })
    }

    /// Reads the file with the defaults for all consoles. Returns the size of what fits into the
    /// buffer, which is zero without the file.
    #[doc(alias = "ReadKeyValueStoreFirmwareDebug")]
    pub fn read_firmware_debug(&self, buffer: &mut [u8]) -> Result<usize> {
        match self.state.lock().firmware_debug(&self.console) {
            Ok(file_system) => read_all_bytes(&mut SystemDataFile::open(file_system)?, buffer),
            Err(_) => Ok(0),
        }
    }

    /// Reads the file with the defaults for the model. See
    /// [`read_firmware_debug`](Self::read_firmware_debug).
    #[doc(alias = "ReadKeyValueStorePlatformConfiguration")]
    pub fn read_platform_configuration(&self, buffer: &mut [u8]) -> Result<usize> {
        match self.state.lock().platform_config(&self.console) {
            Ok(file_system) => read_all_bytes(&mut SystemDataFile::open(file_system)?, buffer),
            Err(_) => Ok(0),
        }
    }

    /// Reads the file with the changes. See [`read_firmware_debug`](Self::read_firmware_debug).
    #[doc(alias = "ReadKeyValueStoreSaveData")]
    pub fn read_save_data(&self, buffer: &mut [u8]) -> Result<usize> {
        match self.state.lock().save_data(&self.console) {
            Ok(save_data) => read_all_bytes(save_data.open_file()?, buffer),
            Err(_) => Ok(0),
        }
    }

    /// Reads all values again.
    #[doc(alias = "ReloadKeyValueStoreForDebug")]
    pub fn reload(&self) -> Result {
        let mut state = self.state.lock();
        state.load(&self.console)?;
        state.is_loaded = true;
        Ok(())
    }

    /// Reads all values from other files than usual.
    #[doc(alias = "LoadKeyValueStoreMapForDebug")]
    pub fn reload_from(
        &self,
        changes: &mut SystemSaveData,
        firmware_debug: &mut SystemSaveData,
        platform_configuration: &mut SystemSaveData,
    ) -> Result {
        self.with_state_forced(|state| {
            state.map.clear();
            state.map.load_defaults(firmware_debug.open_file()?)?;
            state
                .map
                .load_defaults(platform_configuration.open_file()?)?;
            state.map.load_changes(changes.open_file()?)
        })
    }

    /// Makes all values the default.
    #[doc(alias = "ResetKeyValueStoreSaveData")]
    pub fn reset(&self) -> Result {
        self.with_state(|state| {
            state.map.reset();
            self.save(state)
        })
    }

    /// Writes all defaults to `defaults`, and the changes to the save data of the store.
    #[doc(alias = "SaveKeyValueStoreAllForDebug")]
    pub fn save_all(&self, defaults: &mut SystemSaveData) -> Result {
        self.with_state(|state| {
            let file = defaults.open_file_to_write()?;
            state.map.save(file, Selection::Defaults);
            defaults.commit()?;
            self.save(state)
        })
    }

    /// Puts the changes into the file in memory. The timer lets it go to the save data.
    #[doc(alias = "SaveKeyValueStoreMapCurrent")]
    fn save(&self, state: &mut State) -> Result {
        state.save_data(&self.console)?;
        let State { map, save_data, .. } = state;
        let save_data = save_data.as_mut().expect("the save data is open");
        map.save(save_data.open_file_to_write()?, Selection::Changes);
        self.timer.start_one_shot(WRITE_DELAY);
        Ok(())
    }

    /// Waits for changes, and writes them to the save data 500 ms after the last one.
    ///
    /// A thread has to call this in a loop. An error aborts, because the caller of the change does
    /// not wait for it.
    #[doc(alias = "InvokeWriteBackLoop")]
    pub fn write_back(&self) {
        self.timer.wait();
        if let Some(save_data) = &mut self.state.lock().save_data {
            expect_success(save_data.commit());
        }
    }
}

impl State {
    #[doc(alias = "GetSystemData")]
    fn firmware_debug(&mut self, console: &impl Console) -> Result<&dyn FileSystem> {
        open_once(&mut self.firmware_debug, || {
            console.open_system_data(SystemDataId::FIRMWARE_DEBUG_SETTINGS)
        })
    }

    fn platform_config(&mut self, console: &impl Console) -> Result<&dyn FileSystem> {
        open_once(&mut self.platform_config, || {
            console.open_system_data(platform_config_id(console.hardware_type()))
        })
    }

    #[doc(alias = "GetSystemSaveData")]
    fn save_data(&mut self, console: &impl Console) -> Result<&mut SystemSaveData> {
        if self.save_data.is_none() {
            self.save_data = Some(SystemSaveData::open(console, &SAVE_DATA, false)?);
        }
        Ok(self.save_data.as_mut().expect("the save data is open"))
    }

    #[doc(alias = "LoadKeyValueStoreMap")]
    fn load(&mut self, console: &impl Console) -> Result {
        self.map.clear();
        let mut file = SystemDataFile::open(self.firmware_debug(console)?)?;
        self.map.load_defaults(&mut file)?;
        let mut file = SystemDataFile::open(self.platform_config(console)?)?;
        self.map.load_defaults(&mut file)?;

        if !console.is_development() || self.save_data(console).is_err() {
            return Ok(());
        }
        let Self { map, save_data, .. } = self;
        let save_data = save_data.as_mut().expect("the save data is open");
        let result = save_data
            .open_file()
            .and_then(|file| map.load_changes(file));
        if let Err(error) = result {
            map.reset();
            ams_diag::log!(module: "settings", severity: Warn, "cannot load the changes of the settings: {error}");
        }
        Ok(())
    }
}

fn open_once(
    file_system: &mut Option<Arc<dyn FileSystem>>,
    open: impl FnOnce() -> Result<Arc<dyn FileSystem>>,
) -> Result<&dyn FileSystem> {
    if file_system.is_none() {
        *file_system = Some(open()?);
    }
    Ok(&**file_system.as_ref().expect("the file system is open"))
}

/// # Panics
///
/// If the model is unknown.
fn platform_config_id(model: HardwareType) -> SystemDataId {
    match model {
        HardwareType::ICOSA => SystemDataId::PLATFORM_CONFIG_ICOSA,
        HardwareType::IOWA => SystemDataId::PLATFORM_CONFIG_ICOSA_MARIKO,
        HardwareType::COPPER => SystemDataId::PLATFORM_CONFIG_COPPER,
        HardwareType::HOAG => SystemDataId::PLATFORM_CONFIG_HOAG,
        HardwareType::CALCIO => SystemDataId::PLATFORM_CONFIG_CALCIO,
        HardwareType::AULA => SystemDataId::PLATFORM_CONFIG_AULA,
        _ => panic!("unknown model {model:?}"),
    }
}
