// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The images that clients have open.
//!
//! All clients of a program share one image. A thread builds it, so that clients can already have
//! the storage while they start. They wait when they read from it. The image stays for a moment
//! after the last client closes it, because programs often open the same one again.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use core::{fmt, mem};

use ams_fs::{
    FileStorage, OpenDirectoryMode, OpenMode, OperationId, QueryRangeInfo, Storage,
    StorageForBatchRead,
};
use ams_mitm_core::{is_initialized, sd_card};
use ams_ncm_types::ProgramId;
use ams_os::thread::{self, ThreadStorage, system};
use ams_os::{ConditionVariable, MessageQueue, Mutex, expect_success};
use ams_results::{Result, fs};
use ams_sm::OverrideStatus;
use ams_util::TimeSpan;

use crate::dynamic_heap::DynamicHeap;
use crate::heap::BuildHeap;
use crate::romfs::{LayeredRomFs, LooseFiles};

const COLLECT_INTERVAL: TimeSpan = TimeSpan::from_millis(500);

enum State {
    /// The image of the program and the one from the SD card.
    Waiting(Box<dyn Storage>, Option<Box<dyn Storage>>),
    Building,
    Ready(Arc<LayeredRomFs>),
}

/// An image that is there after a while.
#[doc(alias = "LayeredRomfsStorageImpl")]
struct SharedImage {
    program_id: ProgramId,
    state: Mutex<State>,
    ready: ConditionVariable,
}

impl SharedImage {
    fn new(program_id: ProgramId, original: Box<dyn Storage>) -> Self {
        let replacement = open_replacement(program_id).ok();
        Self {
            program_id,
            state: Mutex::new(State::Waiting(original, replacement)),
            ready: ConditionVariable::new(),
        }
    }

    fn wait(&self) -> Arc<LayeredRomFs> {
        let mut state = self.state.lock();
        loop {
            if let State::Ready(image) = &*state {
                return image.clone();
            }
            self.ready.wait(&mut state);
        }
    }

    #[doc(alias = "InitializeImpl")]
    fn build(&self, heap: &BuildHeap) -> Result {
        let state = mem::replace(&mut *self.state.lock(), State::Building);
        let State::Waiting(original, replacement) = state else {
            unreachable!("nobody else builds an image");
        };
        let create_metadata = |size| {
            let path = sd_card::contents_path(self.program_id, "romfs_metadata.bin")?;
            sd_card::create_and_open(&*sd_card::file_system()?, path.as_path(), size)
        };
        let loose = loose_files(self.program_id);
        let image = LayeredRomFs::new(original, replacement, loose, create_metadata, heap)?;
        *self.state.lock() = State::Ready(Arc::new(image));
        self.ready.notify_all();
        Ok(())
    }
}

/// Opens the image on the SD card that lies between that of the program and single files.
fn open_replacement(program_id: ProgramId) -> Result<Box<dyn Storage>> {
    let path = sd_card::contents_path(program_id, "romfs.bin")?;
    let file_system = sd_card::file_system()?;
    let storage = FileStorage::open(&*file_system, path.as_path(), OpenMode::READ)?;
    Ok(Box::new(storage))
}

/// Returns the folder with single files if there is one.
fn loose_files(program_id: ProgramId) -> Option<LooseFiles> {
    if !is_initialized() {
        return None;
    }
    let root = sd_card::contents_path(program_id, "romfs").ok()?;
    let file_system = sd_card::file_system().ok()?;
    file_system
        .open_directory(root.as_path(), OpenDirectoryMode::DIRECTORY)
        .ok()?;
    Some(LooseFiles { file_system, root })
}

#[doc(alias = "LayeredRomfsStorageHolder")]
struct Entry {
    image: Arc<SharedImage>,
    is_process_image: bool,
    has_second_chance: bool,
}

impl Entry {
    /// Returns whether a client or the thread that builds has the image. Others only get it from the
    /// entry, so this cannot change from false to true while the images are locked.
    fn is_used(&self) -> bool {
        Arc::strong_count(&self.image) > 1
    }

    /// Returns whether the image stays. An unused one goes away the second time.
    fn survives(&mut self) -> bool {
        let is_used = self.is_used();
        let survives = is_used || self.has_second_chance;
        self.has_second_chance = is_used;
        survives
    }
}

#[doc(alias = "g_storage_set")]
static IMAGES: Mutex<BTreeMap<u64, Entry>> = Mutex::new(BTreeMap::new());
#[doc(alias = "g_req_mq")]
static REQUESTS: MessageQueue<Arc<SharedImage>, 1> = MessageQueue::new();
/// Is locked while an image is built. When the images need a lock too, this one is first.
#[doc(alias("g_initialization_mutex", "g_romfs_build_lock"))]
static DYNAMIC_HEAP: Mutex<DynamicHeap> = Mutex::new(DynamicHeap::new());

#[doc(alias = "RomfsInitializerThreadFunction")]
fn build_images() {
    loop {
        let image = REQUESTS.receive();
        let mut dynamic_heap = DYNAMIC_HEAP.lock();
        let heap = dynamic_heap.for_build(image.program_id);
        expect_success(image.build(&heap));
        // Whoever gets the lock next can rely on it that this thread does not use the image.
        drop(image);
    }
}

#[doc(alias = "RomfsFinalizerThreadFunction")]
fn collect_images() {
    loop {
        IMAGES.lock().retain(|_, entry| entry.survives());
        thread::sleep(COLLECT_INTERVAL);
    }
}

fn start_threads() {
    static BUILDER: ThreadStorage<0x8000> = ThreadStorage::new();
    static COLLECTOR: ThreadStorage<0x2000> = ThreadStorage::new();
    static ARE_RUNNING: Mutex<bool> = Mutex::new(false);

    let mut are_running = ARE_RUNNING.lock();
    if !mem::replace(&mut *are_running, true) {
        let builder = system::MITM_FS_ROM_FILE_SYSTEM_INITIALIZE_THREAD.options();
        let collector = system::MITM_FS_ROM_FILE_SYSTEM_FINALIZE_THREAD.options();
        // The program never ends, so nobody waits for the threads.
        mem::forget(expect_success(BUILDER.spawn(&builder, build_images)));
        mem::forget(expect_success(COLLECTOR.spawn(&collector, collect_images)));
    }
}

/// The storage of one client for an image that it shares with others.
pub(crate) struct LayeredStorage {
    image: Arc<SharedImage>,
    /// The storage of the real service, if the image does not use it. The object of the client has
    /// its ID, which has to stay in use.
    _unused: Option<Box<dyn Storage>>,
}

impl LayeredStorage {
    /// Opens the image of a program or of its data. `original` is what the client asked for.
    ///
    /// Images that programs start with are large, so there is only one that nobody uses.
    #[doc(alias("GetLayeredRomfsStorage", "GetLayeredRomfsStorageForBatchRead"))]
    pub fn open(
        program_id: ProgramId,
        original: impl Storage + 'static,
        is_process_image: bool,
    ) -> Self {
        let mut images = IMAGES.lock();
        if let Some(entry) = images.get(&program_id.0) {
            return Self {
                image: entry.image.clone(),
                _unused: Some(Box::new(original)),
            };
        }
        if is_process_image {
            images.retain(|_, entry| entry.is_used() || !entry.is_process_image);
        }
        let image = Arc::new(SharedImage::new(program_id, Box::new(original)));
        let entry = Entry {
            image: image.clone(),
            is_process_image,
            has_second_chance: true,
        };
        images.insert(program_id.0, entry);
        drop(images);

        start_threads();
        REQUESTS.send(image.clone());
        Self {
            image,
            _unused: None,
        }
    }
}

impl fmt::Debug for LayeredStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LayeredStorage")
            .field("program_id", &self.image.program_id)
            .finish_non_exhaustive()
    }
}

impl Storage for LayeredStorage {
    /// Ends the program if the SD card or the real service fail, because games do not expect that.
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let image = self.image.wait();
        if !(0..image.size()).contains(&offset) {
            return Err(fs::INVALID_OFFSET);
        }
        expect_success(image.read(offset, buffer));
        Ok(())
    }

    fn write(&self, _offset: i64, _buffer: &[u8]) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn flush(&self) -> Result {
        Ok(())
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }

    fn size(&self) -> Result<i64> {
        Ok(self.image.wait().size())
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        _offset: i64,
        size: i64,
        _input: &[u8],
    ) -> Result {
        match operation {
            OperationId::INVALIDATE if size == 0 => Ok(()),
            OperationId::QUERY_RANGE if size == 0 => {
                if output.len() != size_of::<QueryRangeInfo>() {
                    return Err(fs::INVALID_SIZE);
                }
                output.fill(0);
                Ok(())
            }
            _ => Err(fs::UNSUPPORTED_OPERATION.into()),
        }
    }
}

impl StorageForBatchRead for LayeredStorage {
    fn batch_read(&self, _outputs: [&mut [u8]; 7], _input: &[u8]) -> Result {
        Err(fs::UNSUPPORTED_OPERATION.into())
    }
}

/// Prepares the memory for the image of a program that starts next.
///
/// Returns how much memory of applications this program needs for that. The process manager has to
/// leave it free.
///
/// # Panics
///
/// Panics if somebody still has the image of the last game open that needed such memory.
#[doc(alias("ConfigureDynamicHeap", "FinalizeLayeredRomfsStorage"))]
pub fn prepare_launch(program_id: ProgramId, status: OverrideStatus, is_application: bool) -> u64 {
    if !is_application {
        return 0;
    }
    let mut dynamic_heap = DYNAMIC_HEAP.lock();
    if let Some(last) = dynamic_heap.program_id() {
        IMAGES.lock().remove(&last.0);
        dynamic_heap.reset();
    }
    if !status.is_program_specific() || !sd_card::has_romfs_content(program_id) {
        return 0;
    }
    dynamic_heap.configure(program_id) as u64
}
