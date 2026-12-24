// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A web applet before 3.0.0 asks for the pages of programs.

mod common;

use ams_ncm_types::{ContentType, ProgramId};
use ams_os::Mutex;
use ams_results::ncm;
use ams_sf::*;
use ams_sm::ServiceName;
use ams_svc_user::simulation;

use common::*;

const NAME: ServiceName = ServiceName::new("ns:am");

interface! {
    trait IReal(0) => RealClient {
        [21] fn path(&self, path: OutBuffer<'_>, id: ProgramId, kind: ContentType) -> Result;
        [22] fn other(&self) -> Result<u32>;
        [23] fn resolve(&self, id: ProgramId, kind: ContentType) -> Result;
    }
}

#[derive(Default)]
struct Real {
    calls: Mutex<Vec<(ProgramId, ContentType)>>,
}

impl IReal for Real {
    fn path(&self, mut path: OutBuffer<'_>, id: ProgramId, kind: ContentType) -> Result {
        path.copy_from(format!("{id} {}\0", kind.0).as_bytes());
        Ok(())
    }

    fn other(&self) -> Result<u32> {
        Ok(1)
    }

    fn resolve(&self, id: ProgramId, kind: ContentType) -> Result {
        self.calls.lock().push((id, kind));
        match id {
            GAME => Ok(()),
            _ => Err(ncm::CONTENT_NOT_FOUND),
        }
    }
}

#[test]
fn applets_find_other_pages() {
    let real: &'static Real = Box::leak(Box::default());
    simulation::run(|| {
        let object = Object::<dyn IReal>::from_static(real);
        start(NAME, TargetFirmware::V2_0_0, object);
        let client = RealClient::from(connect(NAME, web_applet()));
        const DOCUMENT: ContentType = ContentType::HTML_DOCUMENT;
        const LEGAL: ContentType = ContentType::LEGAL_INFORMATION;
        let missing = Err(ncm::CONTENT_NOT_FOUND);
        let cases = [
            (HBL, DOCUMENT, Ok(())),
            (HBL, LEGAL, Ok(())),
            (GUIDE, DOCUMENT, Ok(())),
            (GUIDE, LEGAL, missing),
            (GAME, DOCUMENT, Ok(())),
            (OTHER, DOCUMENT, missing),
        ];
        for (program_id, kind, expected) in cases {
            assert_eq!(client.resolve(program_id, kind), expected, "{program_id}");
        }
        // The service remembers all of them.
        assert_eq!(*real.calls.lock(), cases.map(|(id, kind, _)| (id, kind)));

        let mut path = [0; 0x20];
        client.path(&mut path, GAME, DOCUMENT).unwrap();
        assert_eq!(path[..19], *b"0100000000030000 4\0");
        assert_eq!(client.other(), Ok(1));
        // Other programs do not need this.
        let client = RealClient::from(connect(NAME, OTHER));
        assert_eq!(client.resolve(HBL, DOCUMENT), missing);
    });
}
