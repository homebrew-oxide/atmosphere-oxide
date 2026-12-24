// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! File systems of other processes that replace the code of programs.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;

use ams_fs::{FileSystem, try_arc};
use ams_fs_client::RemoteFileSystem;
use ams_fssrv_sf::FileSystemClient;
use ams_ncm_types::ProgramId;
use ams_os::Mutex;
use ams_results::{Result, fs};
use ams_sf::Session;
use ams_svc_user::OwnedHandle;

#[doc(alias = "MaxExternalCodeFileSystem")]
const MAX_COUNT: usize = 0x10;

#[doc(alias = "g_ecs_map")]
static FILE_SYSTEMS: Mutex<BTreeMap<ProgramId, Arc<dyn FileSystem>>> = Mutex::new(BTreeMap::new());

/// Sessions whose file systems nobody has used yet.
#[doc(alias = "g_hnd_map")]
static SESSIONS: Mutex<BTreeMap<ProgramId, OwnedHandle>> = Mutex::new(BTreeMap::new());

/// Returns the file system that replaces the code of a program, if there is one.
#[doc(alias = "GetExternalCodeFileSystem")]
pub fn file_system(program_id: ProgramId) -> Result<Option<Arc<dyn FileSystem>>> {
    if let Some(file_system) = FILE_SYSTEMS.lock().get(&program_id) {
        return Ok(Some(file_system.clone()));
    }
    let Some(session) = SESSIONS.lock().remove(&program_id) else {
        return Ok(None);
    };
    // No command of a file system needs the size of the pointer buffer, and homebrew servers do not
    // always answer the question for it.
    let session = Session::without_pointer_buffer(session);
    let file_system = RemoteFileSystem::from(FileSystemClient::from(session));
    let file_system: Arc<dyn FileSystem> = try_arc(file_system, fs::ALLOCATION_MEMORY_FAILED_NEW)?;
    FILE_SYSTEMS.lock().insert(program_id, file_system.clone());
    Ok(Some(file_system))
}

/// Replaces the code of a program with the file system that the caller serves on the session that
/// this returns.
#[doc(alias = "CreateExternalCode")]
pub fn create(program_id: ProgramId) -> Result<OwnedHandle> {
    let (server, client) = ams_svc_user::create_session(false, 0)?;
    let mut sessions = SESSIONS.lock();
    // Otherwise the new session is closed here. Upstream leaks its handle.
    if sessions.len() < MAX_COUNT && !sessions.contains_key(&program_id) {
        sessions.insert(program_id, client);
    }
    Ok(server)
}

/// Uses the normal code of a program again.
#[doc(alias = "DestroyExternalCode")]
pub fn destroy(program_id: ProgramId) {
    FILE_SYSTEMS.lock().remove(&program_id);
    SESSIONS.lock().remove(&program_id);
}
