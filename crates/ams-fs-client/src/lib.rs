// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Files and file systems of the file system service.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod access_log;
mod accessor;
mod content;
mod context;
mod data;
mod device;
mod directories;
mod files;
mod host;
mod mount_name;
mod mount_table;
mod priority;
mod remote;
mod report;
mod save_data;
mod session;

pub use access_log::{
    StartAccessLogPrinter, global_access_log_mode, output_access_log_to_only_sd_card,
    register_start_access_log_printer, set_global_access_log_mode, set_local_access_log,
    set_local_system_access_log_for_debug,
};
pub use content::*;
pub use context::{
    AbortSpecifier, ResultHandler, ScopedAutoAbortDisabler, ScopedResultHandler, is_abort_needed,
    set_default_result_handler, set_enabled_auto_abort, set_result_handled_by_application,
};
pub use data::*;
pub use device::*;
pub use directories::*;
pub use files::*;
pub use host::{mount_host, mount_host_root, open_host_file_system, unmount_host_root};
pub use mount_name::*;
pub use mount_table::{convert_to_fs_common_path, register, unmount, unregister};
pub use priority::*;
pub use remote::{
    RemoteDirectory, RemoteEventNotifier, RemoteFile, RemoteFileSystem, RemoteStorage,
    RemoteStorageForBatchRead,
};
pub use report::*;
pub use save_data::*;
pub use session::{
    ServiceObject, file_system_proxy, file_system_proxy_for_loader, initialize_for_system,
    initialize_loader_with_session, initialize_with_multi_session_for_system,
    initialize_with_session, open_program_registry,
};
