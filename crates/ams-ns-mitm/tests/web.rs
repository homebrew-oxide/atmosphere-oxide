// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A web applet asks for the pages of programs.

mod common;

use ams_fs::ContentAttributes;
use ams_ncm_types::{ContentType, ProgramId};
use ams_ns_mitm::{DocumentInterfaceClient, WebMitmInterfaceClient};
use ams_os::set_target_firmware;
use ams_results::ncm;
use ams_sf::*;
use ams_sm::ServiceName;
use ams_svc_user::simulation;

use common::*;

const NAME: ServiceName = ServiceName::new("ns:web");
const DOCUMENT: ContentType = ContentType::HTML_DOCUMENT;

interface! {
    trait IRealDocument(0) => RealDocumentClient {
        [21, ..=V15_0_1] fn old_path(
            &self,
            path: OutBuffer<'_>,
            id: ProgramId,
            kind: ContentType,
        ) -> Result;
        [21, V16_0_0..] fn path(
            &self,
            path: OutBuffer<'_>,
            id: ProgramId,
            kind: ContentType,
        ) -> Result<ContentAttributes>;
        [23] fn resolve(&self, id: ProgramId, kind: ContentType) -> Result;
        [92] fn running_program(&self, id: ProgramId) -> Result<ProgramId>;
        [2524] fn path2(
            &self,
            path: OutBuffer<'_>,
            id: ProgramId,
            kind: ContentType,
        ) -> Result<(ProgramId, ContentAttributes)>;
    }
}

interface! {
    trait IReal(0) => RealClient {
        [7988] fn other(&self) -> Result<u32>;
        [7999] fn document(&self) -> Result<Object<dyn IRealDocument>>;
    }
}

struct Real;

impl IReal for Real {
    fn other(&self) -> Result<u32> {
        Ok(1)
    }

    fn document(&self) -> Result<Object<dyn IRealDocument>> {
        Ok(Object::from_static(&Real))
    }
}

impl IRealDocument for Real {
    fn old_path(&self, mut path: OutBuffer<'_>, id: ProgramId, _: ContentType) -> Result {
        path.copy_from(format!("old {id}\0").as_bytes());
        Ok(())
    }

    fn path(
        &self,
        mut path: OutBuffer<'_>,
        id: ProgramId,
        _: ContentType,
    ) -> Result<ContentAttributes> {
        path.copy_from(format!("new {id}\0").as_bytes());
        Ok(ContentAttributes::ALL)
    }

    fn resolve(&self, id: ProgramId, _: ContentType) -> Result {
        match id {
            GAME => Ok(()),
            _ => Err(ncm::CONTENT_NOT_FOUND),
        }
    }

    fn running_program(&self, id: ProgramId) -> Result<ProgramId> {
        Ok(ProgramId(id.0 + 1))
    }

    fn path2(
        &self,
        mut path: OutBuffer<'_>,
        id: ProgramId,
        kind: ContentType,
    ) -> Result<(ProgramId, ContentAttributes)> {
        path.copy_from(format!("two {id}\0").as_bytes());
        Ok((
            ProgramId(id.0 + 2),
            ContentAttributes::from_bits_retain(kind.0),
        ))
    }
}

fn read_path(
    get: impl FnOnce(&mut [u8]) -> Result<ContentAttributes>,
) -> (String, ContentAttributes) {
    let mut path = [0; 0x400];
    let attributes = get(&mut path).unwrap();
    let path = path.split(|&byte| byte == 0).next().unwrap();
    (String::from_utf8_lossy(path).into_owned(), attributes)
}

#[test]
fn applets_find_other_pages() {
    simulation::run(|| {
        let object = Object::<dyn IReal>::from_static(&Real);
        start(NAME, TargetFirmware::V15_0_0, object);
        let session = connect(NAME, web_applet());
        let client = WebMitmInterfaceClient::from(&session);
        let document: DocumentInterfaceClient<_> =
            client.get_document_interface().unwrap().unwrap();
        let missing = Err(ncm::CONTENT_NOT_FOUND);
        for (program_id, kind, expected) in [
            (HBL, DOCUMENT, Ok(())),
            (HBL, ContentType::LEGAL_INFORMATION, Ok(())),
            (GUIDE, DOCUMENT, Ok(())),
            (GUIDE, ContentType::LEGAL_INFORMATION, missing),
            (GAME, DOCUMENT, Ok(())),
            (OTHER, DOCUMENT, missing),
        ] {
            let result = document.resolve_application_content_path(program_id, kind);
            assert_eq!(result, expected, "{program_id}");
        }

        let path = |path: &mut [u8]| document.get_application_content_path(path, GAME, DOCUMENT);
        let expected = (
            "old 0100000000030000".to_owned(),
            ContentAttributes::empty(),
        );
        assert_eq!(read_path(path), expected);
        set_target_firmware(TargetFirmware::V19_0_0);
        let expected = ("new 0100000000030000".to_owned(), ContentAttributes::ALL);
        assert_eq!(read_path(path), expected);
        let (path, attributes) = read_path(|path| {
            let result = document.get_application_content_path2(path, GAME, DOCUMENT);
            result.map(|(program_id, attributes)| {
                assert_eq!(program_id, ProgramId(GAME.0 + 2));
                attributes
            })
        });
        assert_eq!((&*path, attributes.bits()), ("two 0100000000030000", 4));
        let running = document.get_running_application_program_id(GAME);
        assert_eq!(running, Ok(ProgramId(GAME.0 + 1)));

        assert_eq!(RealClient::from(&session).other(), Ok(1));
        // Other programs do not need this.
        let client = RealClient::from(connect(NAME, OTHER));
        let document = client.document().unwrap().unwrap();
        assert_eq!(document.resolve(HBL, DOCUMENT), missing);
    });
}
