// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(target_os = "horizon")]
mod horizon {
    extern crate alloc;

    use alloc::boxed::Box;
    use alloc::sync::Arc;
    use core::mem;

    use ams_common::Version;
    use ams_fatal::{IPrivateService, IService};
    use ams_fatal_server::canvas::PIXEL_COUNT;
    use ams_fatal_server::{
        Clocks, Config, Horizon, Incident, Service, System, check_repair_status, draw, expect,
        is_repair_tool_inserted, lend_image, open_fonts, restart_on_button, show, stop_sound,
        stop_state_transitions, turn_on_backlight, watch_battery, write_report,
    };
    use ams_fs_client::{
        RemoteFileSystem, ServiceObject, file_system_proxy, initialize_for_system,
    };
    use ams_gpio::client::Client as Gpio;
    use ams_mem::StaticHeap;
    use ams_ncm_types::ProgramId;
    use ams_os::memory::{MemoryBlock, set_memory_heap_size};
    use ams_os::thread::system::{FATAL_MAIN, FATALSRV_FATAL_TASK_THREAD};
    use ams_os::thread::{self, IdealCore, ThreadStorage};
    use ams_os::{expect_success, system_tick, target_firmware};
    use ams_pm::Information;
    use ams_results::{Result, svc};
    use ams_runtime::{SystemModule, system_module};
    use ams_settings::SystemSettings;
    use ams_sf::{Object, ServerManager, Session};
    use ams_sm::ServiceName;
    use ams_svc_user::set_unsafe_limit;
    use ams_truetype::Font;
    use nx_services::bpc::BoardPowerControl;
    use nx_services::i2c::I2c;
    use nx_services::pl::SharedFontType;
    use nx_services::psm::PowerStateManager;
    use nx_services::time::{self, ClockType, Time};
    use nx_services::{SystemVersion, spsm};

    #[global_allocator]
    static HEAP: StaticHeap<0x1_0000> = StaticHeap::new();

    const SESSIONS_PER_SERVICE: u32 = 4;
    static SERVER: ServerManager<2, 8> = ServerManager::new();

    static TASKS: [ThreadStorage<0x4000>; 8] = [const { ThreadStorage::new() }; 8];

    /// Returns memory for the image. The usual kind can be gone when a program crashed.
    #[doc(alias = "InitializeFrameBufferPointer")]
    fn image_memory() -> &'static mut [u8] {
        const SIZE: usize = PIXEL_COUNT * 2;
        const HEAP_SIZE: usize = SIZE.next_multiple_of(0x20_0000);

        if set_memory_heap_size(HEAP_SIZE).is_ok() {
            return expect_success(MemoryBlock::from_heap(HEAP_SIZE)).leak();
        }
        let block = MemoryBlock::from_insecure_pool(SIZE).or_else(|_| {
            let mut limit = 0x800_0000;
            while set_unsafe_limit(limit) == Err(svc::LIMIT_REACHED) {
                limit *= 2;
            }
            MemoryBlock::from_unsafe_pool(SIZE)
        });
        expect_success(block).leak()
    }

    /// The services that the tasks use.
    struct Console {
        services: ams_sm::ServiceManager,
        settings: SystemSettings,
        processes: Information,
        gpio: Gpio,
        sd_card: RemoteFileSystem<ServiceObject>,
        clients: nx_services::ServiceManager<Horizon>,
        i2c: I2c<Horizon>,
        board: BoardPowerControl<Horizon>,
        clocks: Clocks<Horizon>,
        battery: PowerStateManager<Horizon>,
        power_state: spsm::PowerStateManager<Horizon>,
        font: Font<'static>,
    }

    impl Console {
        #[doc(alias = "InitializeSystemModule")]
        fn open() -> Self {
            let services = expect_success(ams_sm::ServiceManager::open());
            initialize_for_system();
            let settings = expect_success(SystemSettings::open(&services));
            let processes = expect_success(Information::open(&services));

            let Version {
                major,
                minor,
                micro,
            } = target_firmware().version();
            let version = SystemVersion::new(major, minor, micro).with_atmosphere(true);
            let clients = nx_services::ServiceManager::connect(Horizon, version);
            let mut clients = expect(clients);
            let i2c = expect(I2c::open(&clients));
            let board = expect(BoardPowerControl::open(&clients));
            let clocks = expect(Clocks::open(&clients));
            let battery = expect(PowerStateManager::open(&clients));
            let power_state = expect(spsm::PowerStateManager::open(&clients));
            let fonts = Box::leak(Box::new(expect(open_fonts(&mut clients))));

            let gpio = services.get_service(ServiceName::new("gpio"));
            let gpio = Gpio::new(expect_success(gpio.and_then(Session::new)));
            let sd_card = expect_success(file_system_proxy().open_sd_card_file_system());
            let sd_card = sd_card.expect("the service always returns an object");

            let font = expect(fonts.shared_font_by_type(SharedFontType::STANDARD));
            // SAFETY: The system does not change a font that is loaded.
            #[allow(unsafe_code)]
            let font = expect(unsafe { fonts.bytes(&font) });
            let font = Font::parse(font).expect("the system has valid fonts");

            Self {
                services,
                settings,
                processes,
                gpio,
                sd_card: sd_card.into(),
                clients,
                i2c,
                board,
                clocks,
                battery,
                power_state,
                font,
            }
        }

        /// Returns the time for the names of files, which is the time since the start if there is
        /// no clock.
        #[doc(alias = "TryGetCurrentTimestamp")]
        fn timestamp(&self) -> u64 {
            let has_clock = self.services.has_service(ServiceName::new("time:s"));
            if has_clock != Ok(true) {
                return system_tick().0.cast_unsigned();
            }
            let time = Time::open(&self.clients, time::ServiceType::USER);
            let time = time.and_then(|time| time.current_time(ClockType::LOCAL_SYSTEM_CLOCK));
            time.unwrap_or_else(|_| system_tick().0.cast_unsigned())
        }

        #[doc(alias = "ShowFatalTask")]
        fn show_crash(&self, incident: &Incident) {
            incident.battery_checked.wait();
            let image = image_memory();
            draw(bytemuck::cast_slice_mut(image), &self.font, incident);
            lend_image(bytemuck::cast_slice_mut(image));
            // The picture is gone when this is.
            mem::forget(expect(show(&self.clients)));
        }
    }

    impl System for &'static Console {
        fn program_id(&self, process_id: u64) -> Result<ProgramId> {
            self.processes.program_id(process_id)
        }

        fn config(&self) -> Config {
            Config::read(&self.settings)
        }

        fn start_tasks(&self, incident: Incident) {
            let console = *self;
            let tasks: [fn(&'static Console, &Incident); 8] = [
                |console, incident| {
                    write_report(&console.sd_card, || console.timestamp(), incident);
                },
                |console, incident| watch_battery(incident, &console.battery, &console.board),
                |console, incident| console.show_crash(incident),
                |console, _| stop_sound(&console.i2c, |code| console.gpio.open_pad(code)),
                |console, _| turn_on_backlight(&console.clients),
                |console, _| {
                    let _ = console.clocks.adjust();
                },
                |console, incident| {
                    restart_on_button(incident, |code| console.gpio.open_pad(code), &console.board);
                },
                |console, _| stop_state_transitions(&console.power_state),
            ];

            let incident = Arc::new(incident);
            let options = FATALSRV_FATAL_TASK_THREAD
                .options()
                .on_core(IdealCore::Core(3));
            for (storage, task) in TASKS.iter().zip(tasks) {
                let incident = incident.clone();
                let task = move || task(console, &incident);
                mem::forget(expect_success(storage.spawn(&options, task)));
            }
        }
    }

    struct Fatal;

    impl SystemModule for Fatal {
        fn main() {
            thread::current().set_name(FATAL_MAIN.name);
            let console: &Console = Box::leak(Box::new(Console::open()));
            let service: &Service<&Console> = Box::leak(Box::new(Service::new(console)));
            check_repair_status(
                service,
                &console.settings,
                |code| console.gpio.open_pad(code),
                || is_repair_tool_inserted(&console.clients) == Ok(true),
            );

            let port = |name| {
                let services = &console.services;
                let name = ServiceName::new(name);
                expect_success(services.register_service(name, SESSIONS_PER_SERVICE, false))
            };
            let user: Object<dyn IService> = Object::from_static(service);
            SERVER.register_object(port("fatal:u"), user);
            let private: Object<dyn IPrivateService> = Object::from_static(service);
            SERVER.register_object(port("fatal:p"), private);
            SERVER.run();
        }
    }

    system_module!(Fatal, name = "fatal");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
