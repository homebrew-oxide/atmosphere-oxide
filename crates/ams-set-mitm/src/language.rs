// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The server in front of `set`.

use ams_cfg::{OverrideLocale, Overrides};
use ams_mitm_core::SD_CARD;
use ams_ncm_types::{ProgramId, SystemProgramId};
use ams_os::{Mutex, target_firmware};
use ams_pm::{DebugMonitor, Information};
use ams_results::sf;
use ams_settings::{LanguageCode, RegionCode, SettingsClient};
use ams_sf::{AnyObject, Cmif, ForwardSession, Object, ObjectPool, Result, mitm_interface};
use ams_sm::{MitmProcessInfo, ServiceManager, ServiceName};

use crate::{FORWARDS, MAX_SESSIONS};

pub(crate) const NAME: ServiceName = ServiceName::new("set");

mitm_interface! {
    pub trait ISetMitmInterface(0x7F7B_AF0A) => SetMitmInterfaceClient {
        [0] fn get_language_code(&self) -> Result<LanguageCode>;
        [4] fn get_region_code(&self) -> Result<RegionCode>;
    }
}

static OVERRIDES: Overrides = Overrides::new();

/// What `ns` got for the application that runs, for its next sessions.
struct ApplicationLocale {
    process_id: Option<u64>,
    locale: OverrideLocale,
}

#[doc(alias("g_application_process_id", "g_application_locale"))]
static APPLICATION: Mutex<ApplicationLocale> = Mutex::new(ApplicationLocale {
    process_id: None,
    locale: OverrideLocale {
        language_code: None,
        region_code: None,
    },
});

#[derive(Default)]
struct State {
    /// What the program gets. Nothing is here until the program asks for it the first time.
    locale: OverrideLocale,
    /// Whether the choice of the user is in `locale`.
    has_override: bool,
}

#[doc(alias = "SetMitmService")]
struct Service {
    real: Object<ForwardSession>,
    program_id: ProgramId,
    state: Mutex<State>,
}

/// `ns` asks for the language of the game that runs, to show its name and to start it.
fn is_ns(program_id: ProgramId) -> bool {
    program_id == SystemProgramId::NS.into()
}

#[doc(alias = "ShouldMitm")]
pub(crate) fn should_mitm(client: &MitmProcessInfo) -> bool {
    let program_id = ProgramId(client.program_id);
    is_ns(program_id) || (program_id.is_application() && !client.override_status.is_hbl())
}

fn running_application() -> Result<u64> {
    DebugMonitor::open(&ServiceManager::open()?)?.application_process_id()
}

/// Returns what the user chose for a program, without values that the system does not know.
fn override_locale(program_id: ProgramId) -> OverrideLocale {
    let locale = OVERRIDES.locale(&SD_CARD, program_id);
    let is_known = |code: &LanguageCode| code.is_valid(target_firmware());
    OverrideLocale {
        language_code: locale.language_code.filter(is_known),
        region_code: locale.region_code.filter(|code| code.is_valid()),
    }
}

impl Service {
    fn new(real: Object<ForwardSession>, client: &MitmProcessInfo) -> Self {
        let program_id = ProgramId(client.program_id);
        let mut state = State::default();
        if is_ns(program_id)
            && let Ok(process_id) = running_application()
        {
            let application = APPLICATION.lock();
            if application.process_id == Some(process_id) {
                state.locale = application.locale;
                state.has_override = true;
            }
        }
        Self {
            real,
            program_id,
            state: Mutex::new(state),
        }
    }

    #[doc(alias = "EnsureLocale")]
    fn load(&self, state: &mut State) -> Result {
        if state.has_override {
            return Ok(());
        }
        if is_ns(self.program_id) {
            let process_id = running_application()?;
            let information = Information::open(&ServiceManager::open()?)?;
            state.locale = override_locale(information.program_id(process_id)?);
            *APPLICATION.lock() = ApplicationLocale {
                process_id: Some(process_id),
                locale: state.locale,
            };
        } else {
            state.locale = override_locale(self.program_id);
        }
        state.has_override = true;
        Ok(())
    }

    /// Returns a part of the locale, which comes from the system if the user did not choose it.
    fn get<T: Copy>(
        &self,
        part: fn(&mut OverrideLocale) -> &mut Option<T>,
        ask: impl FnOnce(SettingsClient<Object<ForwardSession>>) -> Result<T>,
    ) -> Result<T> {
        let mut state = self.state.lock();
        // Without an application there is nothing that the user could have chosen.
        let _ = self.load(&mut state);
        if let Some(value) = *part(&mut state.locale) {
            return Ok(value);
        }
        let value = ask(SettingsClient::from(self.real.clone()))?;
        *part(&mut state.locale) = Some(value);
        if is_ns(self.program_id) {
            *part(&mut APPLICATION.lock().locale) = Some(value);
        }
        Ok(value)
    }
}

impl ISetMitmInterface for Service {
    fn get_language_code(&self) -> Result<LanguageCode> {
        self.get(
            |locale| &mut locale.language_code,
            |real| real.get_language_code(),
        )
    }

    fn get_region_code(&self) -> Result<RegionCode> {
        self.get(
            |locale| &mut locale.region_code,
            |real| real.get_region_code(),
        )
    }
}

pub(crate) fn accept() -> Result<(AnyObject<Cmif>, Object<ForwardSession>)> {
    static SERVICES: ObjectPool<Service, MAX_SESSIONS> = ObjectPool::new();
    let (client, real) = ams_mitm::acknowledge(NAME, &FORWARDS)?;
    let service: Object<dyn ISetMitmInterface> = SERVICES
        .insert(Service::new(real.clone(), &client))
        .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
    Ok((service.into(), real))
}
