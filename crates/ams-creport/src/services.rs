// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::format;
use alloc::vec::Vec;

use ams_fatal::{Policy, ServiceClient};
use ams_os::{system_tick, target_firmware};
use ams_pgl::Shell;
use ams_results::Result;
use ams_sf::{OutNonSecureBuffer, SendProcessId, Session, TargetFirmware, interface};
use ams_sm::{ServiceManager, ServiceName};
use ams_time::{Clocks, ServiceType, SystemClock};

use crate::file::ReportFile;
use crate::{Arguments, Crash, CrashReport};

/// The largest picture. Upstream uses the memory of the report for it as well.
const SCREENSHOT_SIZE_MAX: usize = 0x8_0000;

interface! {
    /// `ns:dev`, only with the command that ends a process.
    pub trait IDevelopInterface(0) => DevelopInterfaceClient {
        [1] fn terminate_process(&self, process_id: u64) -> Result;
    }
}

interface! {
    /// `caps:sc`, only with the command for pictures of crashes.
    pub trait IScreenShotControlService(0) => ScreenShotControlServiceClient {
        /// Returns the size of the picture. The timeout is in nanoseconds.
        #[doc(alias = "CaptureJpegScreenshot")]
        [1204, V9_0_0..] fn capture_jpeg_screen_shot(
            &self,
            buffer: OutNonSecureBuffer<'_>,
            layer_stack: u32,
            timeout: i64,
        ) -> Result<u64>;
    }
}

/// Reports a crash and ends the process. The SD card must be mounted as `sdmc`.
pub fn run(arguments: &Arguments, services: &ServiceManager) {
    let Some(report) = CrashReport::collect(arguments.process_id) else {
        return;
    };
    let timestamp = current_time(services).unwrap_or_else(|| system_tick().0.cast_unsigned());
    let crash = report.save(timestamp);
    if target_firmware() >= TargetFirmware::V9_0_0 && crash.is_application() {
        // Upstream does not look at `is_screenshot_enabled` either, because the picture stays on
        // the SD card.
        let _ = save_screenshot(services, &crash, timestamp);
    }

    if target_firmware() < TargetFirmware::V11_0_0 || !arguments.is_jit_debug_enabled {
        // The process can be gone already.
        let _ = terminate_process(services, arguments.process_id);
    }
    if crash.is_fatal(arguments.has_extra_info) {
        let _ = show_fatal_screen(services, &crash);
    }
}

#[doc(alias = "TryGetCurrentTimestamp")]
fn current_time(services: &ServiceManager) -> Option<u64> {
    if !services.has_service(ServiceName::new("time:s")).ok()? {
        return None;
    }
    let clocks = Clocks::open(services, ServiceType::User).ok()?;
    let time = clocks.current_time(SystemClock::Local).ok()?;
    Some(time.0.cast_unsigned())
}

fn save_screenshot(services: &ServiceManager, crash: &Crash, timestamp: u64) -> Result {
    const APPLICATION_FOR_DEBUG: u32 = 6;
    const TIMEOUT: i64 = 10_000_000_000;

    let mut picture = Vec::new();
    if picture.try_reserve_exact(SCREENSHOT_SIZE_MAX).is_err() {
        return Ok(());
    }
    picture.resize(SCREENSHOT_SIZE_MAX, 0);

    let session = Session::new(services.get_service(ServiceName::new("caps:sc"))?)?;
    let client = ScreenShotControlServiceClient::from(session);
    let size = client.capture_jpeg_screen_shot(&mut picture, APPLICATION_FOR_DEBUG, TIMEOUT)?;
    picture.truncate(size as usize);

    let program_id = crash.program_id().0;
    let path = format!("sdmc:/atmosphere/crash_reports/{timestamp:011}_{program_id:016x}.jpg");
    ReportFile::create(&path, &mut Vec::new())?.write(&picture);
    Ok(())
}

fn terminate_process(services: &ServiceManager, process_id: u64) -> Result {
    if target_firmware() >= TargetFirmware::V10_0_0 {
        Shell::open(services)?.terminate_process(process_id)
    } else {
        let session = Session::new(services.get_service(ServiceName::new("ns:dev"))?)?;
        DevelopInterfaceClient::from(session).terminate_process(process_id)
    }
}

#[doc(alias = "fatalThrowWithContext")]
fn show_fatal_screen(services: &ServiceManager, crash: &Crash) -> Result {
    let session = Session::new(services.get_service(ServiceName::new("fatal:u"))?)?;
    let policy = match target_firmware() >= TargetFirmware::V3_0_0 {
        true => Policy::ERROR_SCREEN,
        false => Policy::ERROR_REPORT_AND_ERROR_SCREEN,
    };
    let context = crash.fatal_context();
    let client = ServiceClient::from(session);
    client.throw_fatal_with_cpu_context(crash.result(), SendProcessId, policy, &context)
}
