// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ldr::ProgramInfoFlags;
use ams_os::set_target_firmware;
use ams_pm::{LaunchFlags, ResourceLimitGroup, ResourceLimitValue};
use ams_results::{pm, svc};
use ams_sf::TargetFirmware;
use ams_spl::MemoryArrangement;
use ams_svc::LimitableResource;
use ams_svc_user::simulation;
use ams_util::TimeSpan;

use super::console::{MB, with_console};
use crate::resource_limits::fixed_memory;

#[test]
fn divides_the_memory_like_the_original() {
    use MemoryArrangement::*;

    let sizes = |arrangement, firmware, is_trace_enabled| {
        fixed_memory(arrangement, firmware, is_trace_enabled).map(|size| size / MB)
    };
    let (v1, v3, v4) = (
        TargetFirmware::V1_0_0,
        TargetFirmware::V3_0_0,
        TargetFirmware::V4_0_0,
    );
    assert_eq!(sizes(Standard, v1, false), [301, 3253, 535]);
    assert_eq!(sizes(Standard, v3, false), [301, 3285, 503]);
    assert_eq!(sizes(Standard, v4, false), [311, 3285, 493]);
    assert_eq!(sizes(Standard, v4, true), [311, 3285, 477]);
    assert_eq!(sizes(StandardForAppletDev, v4, false), [513, 2048, 1528]);
    assert_eq!(sizes(StandardForSystemDev, v4, false), [370, 3285, 434]);
    assert_eq!(sizes(Expanded, v4, false), [685, 4916, 536]);
    assert_eq!(sizes(ExpandedForAppletDev, v1, false), [685, 3253, 2199]);
}

#[test]
fn sets_all_limits() {
    with_console(TargetFirmware::V5_0_0, |console, _| {
        let limits = |group| core::array::from_fn(|resource| console.limit(group, resource));
        assert_eq!(limits(0), [591 * MB, 608, 700, 136, 893]);
        assert_eq!(limits(1), [3000 * MB, 96, 0, 32, 1]);
        assert_eq!(limits(2), [500 * MB, 96, 0, 32, 6]);
        assert_eq!(console.take_log().len(), 15);
    });
    with_console(TargetFirmware::V4_1_0, |console, _| {
        let memory = [0, 1, 2].map(|group| console.limit(group, 0) / MB);
        assert_eq!(memory, [311, 3285, 493]);
    });
}

#[test]
fn takes_memory_from_applications() {
    with_console(TargetFirmware::V5_0_0, |console, manager| {
        console.take_log();
        let boost = |size| manager.boost_system_memory_resource_limit(size);
        boost(8).unwrap();
        let memory = 3000 * MB;
        let increase = [
            format!("application limit 0 {}", memory - 8),
            "unsafe limit 8".into(),
        ];
        assert_eq!(console.take_log(), increase);
        boost(8).unwrap();
        assert!(console.take_log().is_empty());
        boost(2).unwrap();
        let decrease = [
            "unsafe limit 2".into(),
            format!("application limit 0 {}", memory - 2),
        ];
        assert_eq!(console.take_log(), decrease);

        assert_eq!(boost(memory), Err(pm::INVALID_SIZE));
        assert_eq!(boost(u64::MAX), Err(pm::INVALID_SIZE));
        console.fail("application limit");
        assert_eq!(boost(3), Err(svc::LIMIT_REACHED));
        console.succeed();
        console.take_log();
        boost(2).unwrap();
        assert!(console.take_log().is_empty());
    });
}

#[test]
fn gives_memory_to_the_system_before_5_0_0() {
    with_console(TargetFirmware::V4_1_0, |console, manager| {
        console.take_log();
        let (system, application) = (311 * MB, 3285 * MB);
        manager.boost_system_memory_resource_limit(8).unwrap();
        let increase = [
            format!("application limit 0 {}", application - 8),
            format!("system limit 0 {}", system + 8),
        ];
        assert_eq!(console.take_log(), increase);
        manager.boost_system_memory_resource_limit(0).unwrap();
        let decrease = [
            format!("system limit 0 {system}"),
            format!("application limit 0 {application}"),
        ];
        assert_eq!(console.take_log(), decrease);
    });
}

#[test]
fn allows_more_threads_once() {
    with_console(TargetFirmware::V5_0_0, |console, manager| {
        console.take_log();
        for _ in 0..2 {
            manager.boost_application_thread_resource_limit().unwrap();
            manager.boost_system_thread_resource_limit().unwrap();
            let log = console.take_log();
            assert_eq!(
                log,
                [
                    "application limit 1 256",
                    "applet limit 1 256",
                    "system limit 1 1024"
                ]
            );
        }
    });
}

#[test]
fn waits_for_the_end_of_the_last_application() {
    with_console(TargetFirmware::V14_0_0, |console, manager| {
        let application = console.add_program(0x10, ProgramInfoFlags::APPLICATION);
        // The first resource is free after three questions, and the memory after two.
        console.set_usage(&[2, 1, 0, 0, 5], &[96 * MB, 0]);
        let start = simulation::now();
        manager
            .launch_program(application, LaunchFlags::empty())
            .unwrap();
        let waited = simulation::now() - start;
        assert!(waited >= TimeSpan::from_millis(4), "{waited:?}");
        assert!(waited < TimeSpan::from_millis(5), "{waited:?}");

        // Later versions ignore the memory for recordings.
        set_target_firmware(TargetFirmware::V15_0_0);
        console.change(0x80, ams_svc::ProcessState::TERMINATED);
        console.set_usage(&[], &[95 * MB, 96 * MB, 1]);
        let start = simulation::now();
        manager
            .launch_program(application, LaunchFlags::empty())
            .unwrap();
        assert!(simulation::now() - start < TimeSpan::from_millis(2));
    });
}

#[test]
fn reports_what_groups_use() {
    with_console(TargetFirmware::V5_0_0, |console, manager| {
        console.set_usage(&[0x1_0000_0000, 1, 2, 3, 4, 77], &[]);
        let expected = ResourceLimitValue {
            physical_memory: 0x1_0000_0000,
            thread_count: 1,
            event_count: 2,
            transfer_memory_count: 3,
            session_count: 4,
        };
        assert_eq!(manager.applet_resource_limit_current_value(), expected);
        let expected = ResourceLimitValue {
            physical_memory: 0x20,
            thread_count: 0x21,
            event_count: 0x22,
            transfer_memory_count: 0x23,
            session_count: 0x24,
        };
        assert_eq!(manager.applet_resource_limit_peak_value(), expected);
        let info = manager.current_limit_info(
            ResourceLimitGroup::APPLICATION,
            LimitableResource::THREAD_COUNT_MAX,
        );
        assert_eq!(info, Ok((77, 96)));
    });
}
