// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The clocks with a small time service.

use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_os::{SharedMemory, set_target_firmware};
use ams_results::time;
use ams_sf::*;
use ams_svc_user::{Handle, MemoryPermission, simulation, sleep_thread};
use ams_time::*;
use ams_util::TimeSpan;

const SECOND: i64 = 1_000_000_000;
const SOURCE: [u8; 16] = [7; 16];

struct Clock(i64);

impl ISystemClock for Clock {
    fn current_time(&self) -> Result<PosixTime> {
        Ok(PosixTime(self.0))
    }
}

struct Steady;

impl ISteadyClock for Steady {
    fn current_time_point(&self) -> Result<SteadyClockTimePoint> {
        Ok(SteadyClockTimePoint {
            value: 55,
            source_id: SOURCE,
        })
    }

    fn internal_offset(&self) -> Result<i64> {
        Ok(3 * SECOND)
    }
}

struct Service(Option<Handle>);

impl IStaticService for Service {
    fn user_system_clock(&self) -> Result<Object<dyn ISystemClock>> {
        Ok(Object::from_static(&Clock(1000)))
    }

    fn network_system_clock(&self) -> Result<Object<dyn ISystemClock>> {
        Ok(Object::from_static(&Clock(2000)))
    }

    fn steady_clock(&self) -> Result<Object<dyn ISteadyClock>> {
        Ok(Object::from_static(&Steady))
    }

    fn local_system_clock(&self) -> Result<Object<dyn ISystemClock>> {
        Ok(Object::from_static(&Clock(3000)))
    }

    fn shared_memory(&self) -> Result<OutCopyHandle> {
        let memory = self.0.expect("the version has shared memory");
        Ok(OutCopyHandle::Kept(memory))
    }
}

/// Runs `client` with the clocks of a service.
fn with_clocks(memory: Option<Handle>, client: impl FnOnce(Clocks)) {
    let server: &'static ServerManager<0, 5> = Box::leak(Box::new(ServerManager::new()));
    let storage: &'static ThreadStorage<0x4000> = Box::leak(Box::new(ThreadStorage::new()));
    let service = Box::leak(Box::new(Service(memory)));
    let session = server
        .connect(Object::<dyn IStaticService>::from_static(service))
        .unwrap();
    let thread = storage
        .spawn(&ThreadOptions::new("time", 16), || server.run())
        .unwrap();
    client(Clocks::from_session(Session::new(session).unwrap()).unwrap());
    server.request_stop();
    thread.join();
}

#[test]
fn old_versions_ask_the_service() {
    simulation::run(|| {
        set_target_firmware(TargetFirmware::V5_0_0);
        with_clocks(None, |clocks| {
            assert_eq!(clocks.current_time(SystemClock::User), Ok(PosixTime(1000)));
            assert_eq!(
                clocks.current_time(SystemClock::Network),
                Ok(PosixTime(2000))
            );
            assert_eq!(clocks.current_time(SystemClock::Local), Ok(PosixTime(3000)));
            assert_eq!(clocks.steady_time_point().map(|point| point.value), Ok(55));
            assert_eq!(
                clocks.steady_clock_internal_offset(),
                Ok(TimeSpan::from_secs(3))
            );
        });
    });
}

#[test]
fn new_versions_read_the_shared_memory() {
    simulation::run(|| {
        set_target_firmware(TargetFirmware::V6_0_0);
        let mut memory =
            SharedMemory::create(0x1000, MemoryPermission::READ_WRITE, MemoryPermission::READ)
                .unwrap();
        let mapped = memory.map(MemoryPermission::READ_WRITE).unwrap();
        let write = |offset: usize, data: &[u8]| {
            assert!(offset + data.len() <= mapped.len());
            let target = mapped.cast::<u8>().wrapping_add(offset);
            // SAFETY: The range is in the mapping, and no other thread runs now.
            unsafe { target.copy_from_nonoverlapping(data.as_ptr(), data.len()) };
        };
        let write_i64 = |offset: usize, value: i64| write(offset, &value.to_le_bytes());

        // The counter is odd, so the second copy is the complete one.
        write(0x00, &1_u32.to_le_bytes());
        write_i64(0x08, -1);
        write_i64(0x20, 100 * SECOND);
        write(0x28, &SOURCE);
        // Here it is the first one.
        write(0x38, &4_u32.to_le_bytes());
        write_i64(0x40, 5000);
        write(0x50, &SOURCE);
        write_i64(0x60, -1);

        with_clocks(Some(memory.handle()), |clocks| {
            sleep_thread(10 * SECOND);
            let steady = clocks.steady_time_point().unwrap();
            assert_eq!(steady.source_id, SOURCE);
            assert!((110..115).contains(&steady.value));
            assert_eq!(
                clocks.current_time(SystemClock::User),
                Ok(PosixTime(5000 + steady.value))
            );
            // The clock got its time from a steady clock that does not exist anymore.
            let error = clocks.current_time(SystemClock::Network).unwrap_err();
            assert_eq!(error.to_string(), "2116-0102");

            write_i64(0x08, 200 * SECOND);
            write(0x10, &SOURCE);
            write(0x00, &2_u32.to_le_bytes());
            let later = clocks.steady_time_point().unwrap();
            assert_eq!(later.seconds_since(&steady), Ok(100));
        });
    });
}

#[test]
fn compares_only_time_points_of_one_clock() {
    let point = |value, id| SteadyClockTimePoint {
        value,
        source_id: [id; 16],
    };
    assert_eq!(point(9, 1).seconds_since(&point(4, 1)), Ok(5));
    assert_eq!(
        point(9, 1).seconds_since(&point(4, 2)),
        Err(time::NOT_COMPARABLE)
    );
    assert_eq!(
        point(i64::MAX, 1).seconds_since(&point(-1, 1)),
        Err(time::OVERFLOWED)
    );
}
