// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::svc;
use ams_svc::SvcId;

use super::*;

const THREADS: u64 = 1;
const NUM_RESOURCES: u64 = 5;

#[test]
fn limits_are_read_and_changed() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let [limit, ..] = call(SvcId::CreateResourceLimit, &[]).unwrap();
        let read = |id, which| call(id, &[0, limit, which]).unwrap()[0];
        let ids = [
            SvcId::GetResourceLimitLimitValue,
            SvcId::GetResourceLimitCurrentValue,
            SvcId::GetResourceLimitPeakValue,
        ];
        for id in ids {
            assert_errors(
                id,
                &[
                    (&[0, BAD_HANDLE, NUM_RESOURCES], svc::INVALID_ENUM_VALUE),
                    (&[0, BAD_HANDLE, THREADS], svc::INVALID_HANDLE),
                    (&[0, THIS_PROCESS, THREADS], svc::INVALID_HANDLE),
                ],
            );
            assert_eq!(read(id, THREADS), 0);
        }
        let id = SvcId::SetResourceLimitLimitValue;
        assert_errors(
            id,
            &[
                (&[BAD_HANDLE, NUM_RESOURCES, 0], svc::INVALID_ENUM_VALUE),
                (&[BAD_HANDLE, THREADS, 0], svc::INVALID_HANDLE),
                (&[THIS_PROCESS, THREADS, 0], svc::INVALID_HANDLE),
                // Nothing is in use, which is more than this.
                (&[limit, THREADS, u64::MAX], svc::INVALID_STATE),
            ],
        );
        call(id, &[limit, THREADS, 7]).unwrap();
        assert_eq!(ids.map(|id| read(id, THREADS)), [7, 0, 0]);
        let object: KRef<ResourceLimit> = current::process().get(Handle(limit as u32)).unwrap();
        let which = ams_kern_core::resource::Resource::Threads;
        assert!(object.reserve(which, 5));
        object.release(which, 3);
        assert_eq!(ids.map(|id| read(id, THREADS)), [7, 2, 5]);
        assert_errors(id, &[(&[limit, THREADS, 1], svc::INVALID_STATE)]);
        object.release(which, 2);
        close(limit);
    });
}
