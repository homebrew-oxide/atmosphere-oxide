// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the service counts for error reports.

use ams_fs::{FileSystemProxyErrorInfo, MemoryReportInfo};
use ams_results::Result;

use crate::context::check;
use crate::file_system_proxy;

/// Returns the errors since the last call.
pub fn get_and_clear_file_system_proxy_error_info() -> Result<FileSystemProxyErrorInfo> {
    check(file_system_proxy().get_and_clear_error_info())
}

/// Returns how little memory the service had since the last call.
pub fn get_and_clear_memory_report_info() -> Result<MemoryReportInfo> {
    check(file_system_proxy().get_and_clear_memory_report_info())
}
