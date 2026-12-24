// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the tasks send to the hardware, and when.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use ams_dd::DeviceCode;
use ams_fatal::{CpuContext, Policy};
use ams_fatal_server::{
    Clocks, Config, Crash, Incident, restart_on_button, stop_sound, stop_state_transitions,
    turn_on_backlight, watch_battery,
};
use ams_gpio::{Direction, Pad, Value, device_code};
use ams_results::{Result, ddsf};
use ams_sf::TargetFirmware;
use ams_svc_user::simulation;
use ams_util::TimeSpan;
use common::*;
use nx_mock::{Answer, Mock};
use nx_services::bpc::BoardPowerControl;
use nx_services::i2c::I2c;
use nx_services::psm::{BatteryVoltageState, PowerStateManager};
use nx_services::spsm;

const SHUT_DOWN: u32 = 0;
const REBOOT: u32 = 1;

fn seconds(count: i64) -> TimeSpan {
    TimeSpan::from_secs(count)
}

/// Returns the time without the parts that come from the length of a tick.
fn now() -> TimeSpan {
    TimeSpan::from_millis(simulation::now().as_millis())
}

fn incident(config: Config) -> Incident {
    let context = CpuContext::default();
    Incident::new(Crash::new(error(), Policy::ERROR_SCREEN, context), config)
}

/// Takes the commands and their data without zeros at the end.
fn commands(mock: &Mock) -> Vec<(u32, Vec<u8>)> {
    let requests = mock.requests().into_iter();
    requests
        .filter(|request| !request.is_control() && !request.is_close())
        .map(|request| {
            let data = request.data();
            let end = data.iter().rposition(|&byte| byte != 0);
            (
                request.command(),
                data[..end.map_or(0, |last| last + 1)].to_vec(),
            )
        })
        .collect()
}

/// A pin that somebody pulls down at a certain time.
struct TestPad {
    pressed_at: Option<TimeSpan>,
    log: Rc<RefCell<Vec<(TimeSpan, String)>>>,
}

impl TestPad {
    fn log(&self, what: String) -> Result {
        self.log.borrow_mut().push((now(), what));
        Ok(())
    }
}

impl Pad for TestPad {
    fn direction(&self) -> Result<Direction> {
        Ok(Direction::Input)
    }

    fn set_direction(&self, direction: Direction) -> Result {
        self.log(format!("{direction:?}"))
    }

    fn value(&self) -> Result<Value> {
        let is_pressed = self.pressed_at.is_some_and(|time| now() >= time);
        Ok(if is_pressed { Value::Low } else { Value::High })
    }

    fn set_value(&self, value: Value) -> Result {
        self.log(format!("{value:?}"))
    }
}

#[test]
fn the_codec_loses_its_registers_and_then_its_power() {
    run(TargetFirmware::CURRENT, || {
        let mock = Mock::new();
        let i2c = I2c::open(&connect(&mock, TargetFirmware::CURRENT)).unwrap();
        mock.requests();
        let log = Rc::default();
        stop_sound(&i2c, |code| {
            assert_eq!(code, device_code::CODEC_LDO_EN_TEMP);
            Ok(TestPad {
                pressed_at: None,
                log: Rc::clone(&log),
            })
        });

        let requests = mock.requests();
        // Opens the device 4 and sends three bytes for each register.
        assert_eq!((requests[0].command(), requests[0].data()[0]), (1, 4));
        let writes = requests.iter().filter(|request| {
            !request.is_control() && !request.is_close() && request.command() == 10
        });
        let bytes: Vec<Vec<u8>> = writes.map(|request| request.inputs.concat()).collect();
        assert_eq!(
            bytes,
            [
                [0x01, 0xC8, 0xC8],
                [0x02, 0xC8, 0xC8],
                [0x61, 0, 0],
                [0x62, 0, 0],
                [0x63, 0, 0],
                [0x64, 0, 0],
                [0x65, 0, 0],
                [0x66, 0, 0],
            ]
        );
        let expected = [
            (seconds(0), "Output".to_owned()),
            (TimeSpan::from_millis(200), "Low".to_owned()),
        ];
        assert_eq!(*log.borrow(), expected);
    });
}

#[test]
fn a_console_without_the_codec_goes_on() {
    run(TargetFirmware::CURRENT, || {
        let mock = Mock::new();
        let i2c = I2c::open(&connect(&mock, TargetFirmware::CURRENT)).unwrap();
        mock.reply(Answer::error(nx_sf::ResultCode::new(101, 1)));
        mock.requests();
        stop_sound(&i2c, |_| Err::<TestPad, _>(ddsf::DEVICE_CODE_NOT_FOUND));
        assert_eq!(commands(&mock), [(1, vec![4])]);
    });
}

#[test]
fn clocks_get_the_rates_for_a_crash() {
    let rates = [1_020_000_000_u32, 307_200_000, 1_331_200_000].map(u32::to_le_bytes);

    // Two numbers for each command.
    let mock = Mock::new();
    let services = connect(&mock, TargetFirmware::V7_0_1);
    let clocks = Clocks::open(&services).unwrap();
    mock.requests();
    clocks.adjust().unwrap();
    let expected = [0_u32, 1, 56].map(u32::to_le_bytes);
    let expected = expected.iter().zip(&rates);
    let expected: Vec<_> = expected.map(|(id, hz)| (2, [*id, *hz].concat())).collect();
    assert_eq!(commands(&mock), expected);

    // A session for each module.
    let mock = Mock::new();
    let services = connect(&mock, TargetFirmware::V8_0_0);
    let clocks = Clocks::open(&services).unwrap();
    mock.requests();
    clocks.adjust().unwrap();
    let ids = [0x4000_0001_u32, 0x4000_0002, 0x4000_0039].map(u32::to_le_bytes);
    let expected = ids.iter().zip(&rates).flat_map(|(id, hz)| {
        let open = [&id[..], &[3]].concat();
        [(0, open), (7, hz.to_vec())]
    });
    assert_eq!(commands(&mock), expected.collect::<Vec<_>>());

    // The first error ends the task.
    mock.reply(Answer::error(nx_sf::ResultCode::new(30, 1)));
    assert!(clocks.adjust().is_err());
    assert_eq!(commands(&mock).len(), 1);
}

#[test]
fn turns_the_backlight_on_and_stops_the_state_machine() {
    let mock = Mock::new();
    let services = connect(&mock, TargetFirmware::CURRENT);
    turn_on_backlight(&services);
    let sent = commands(&mock);
    assert_eq!(sent.last(), Some(&(6, vec![])));

    let power = spsm::PowerStateManager::open(&services).unwrap();
    mock.requests();
    stop_state_transitions(&power);
    assert_eq!(commands(&mock), [(10, vec![])]);
}

/// Runs the task for a battery whose state depends on the time. Returns the times of all commands
/// for the power of the console, and whether the screen got the signal.
fn watch(state: fn(TimeSpan) -> BatteryVoltageState) -> (Vec<(TimeSpan, u32)>, bool) {
    run(TargetFirmware::CURRENT, || {
        let (battery, board) = (Mock::new(), Mock::new());
        let services = connect(&battery, TargetFirmware::CURRENT);
        let manager = PowerStateManager::open(&services).unwrap();
        battery.serve(move |request, _| {
            assert_eq!(request.command(), 12);
            Some(Answer::new().data(&state(now()).0.to_le_bytes()))
        });
        let services = connect(&board, TargetFirmware::CURRENT);
        let control = BoardPowerControl::open(&services).unwrap();
        let log = Rc::new(RefCell::new(Vec::new()));
        let commands = Rc::clone(&log);
        board.serve(move |request, _| {
            commands.borrow_mut().push((now(), request.command()));
            Some(Answer::new())
        });

        let incident = incident(config());
        watch_battery(&incident, &manager, &control);
        let commands = log.borrow().clone();
        (commands, incident.battery_checked.try_wait())
    })
}

#[test]
fn an_empty_battery_turns_the_console_off() {
    // One second for the report, and no picture.
    let commands = watch(|_| BatteryVoltageState::NEEDS_SHUTDOWN);
    assert_eq!(commands, (vec![(seconds(1), SHUT_DOWN)], false));

    // The battery gets empty later. The task looks every five seconds.
    let commands = watch(|time| match time {
        time if time < seconds(12) => BatteryVoltageState::NORMAL,
        _ => BatteryVoltageState::NEEDS_SHUTDOWN,
    });
    assert_eq!(commands, (vec![(seconds(15), SHUT_DOWN)], true));
}

#[test]
fn a_low_battery_has_thirty_seconds_to_recover() {
    let commands = watch(|time| match time {
        time if time < seconds(12) => BatteryVoltageState::NORMAL,
        _ => BatteryVoltageState::NEEDS_SLEEP,
    });
    assert_eq!(commands, (vec![(seconds(46), SHUT_DOWN)], true));

    let commands = watch(|time| match time {
        time if time < seconds(12) => BatteryVoltageState::NO_PERFORMANCE_BOOST,
        time if time < seconds(35) => BatteryVoltageState::NEEDS_SLEEP,
        time if time < seconds(100) => BatteryVoltageState::NORMAL,
        _ => BatteryVoltageState::NEEDS_SHUTDOWN,
    });
    assert_eq!(commands, (vec![(seconds(100), SHUT_DOWN)], true));
}

/// What the user does.
#[derive(Clone, Copy, Default)]
struct User {
    volume: Option<(DeviceCode, TimeSpan)>,
    power: Option<TimeSpan>,
}

/// Runs the task until it restarts the console, and returns when it does and which commands it
/// uses to get there.
fn restart(version: TargetFirmware, config: Config, user: User) -> (TimeSpan, Vec<u32>) {
    run(version, || {
        let board = Mock::new();
        let control = BoardPowerControl::open(&connect(&board, version)).unwrap();
        let log = Rc::new(RefCell::new(Vec::new()));
        let commands = Rc::clone(&log);
        board.serve(move |request, _| {
            commands.borrow_mut().push(request.command());
            let is_pressed = user.power.is_some_and(|time| now() >= time);
            let state = match request.command() {
                6 => !is_pressed,
                _ => is_pressed,
            };
            Some(Answer::new().data(&[state.into()]))
        });

        let pads = Rc::default();
        let open_pad = |code| {
            let pressed = user.volume.filter(|(button, _)| *button == code);
            Ok(TestPad {
                pressed_at: pressed.map(|(_, time)| time),
                log: Rc::clone(&pads),
            })
        };
        let incident = incident(config);
        incident.report_done.signal();
        restart_on_button(&incident, open_pad, &control);
        let inputs: Vec<_> = pads.borrow().iter().map(|(_, what)| what.clone()).collect();
        assert_eq!(inputs, ["Input"; 2]);
        let mut commands = log.borrow().clone();
        assert_eq!(commands.pop(), Some(REBOOT));
        commands.dedup();
        (now(), commands)
    })
}

#[test]
fn buttons_restart_the_console() {
    for button in [device_code::BUTTON_VOL_UP, device_code::BUTTON_VOL_DN] {
        let user = User {
            volume: Some((button, seconds(7))),
            ..User::default()
        };
        let restarted = restart(TargetFirmware::CURRENT, config(), user);
        assert_eq!(restarted, (seconds(7), vec![14]));
        // There is no command for the other button.
        let restarted = restart(TargetFirmware::V1_0_0, config(), user);
        assert_eq!(restarted, (seconds(7), vec![]));
    }

    let user = User {
        power: Some(seconds(3)),
        ..User::default()
    };
    let restarted = restart(TargetFirmware::CURRENT, config(), user);
    assert_eq!(restarted, (seconds(3), vec![14]));
    let restarted = restart(TargetFirmware::V13_2_1, config(), user);
    assert_eq!(restarted, (seconds(3), vec![6]));
}

#[test]
fn settings_can_restart_the_console() {
    let mut own = config();
    own.auto_reboot_interval = Some(seconds(20));
    let restarted = restart(TargetFirmware::CURRENT, own.clone(), User::default());
    assert_eq!(restarted.0, seconds(20));

    // The console in a shop shows the crash for ten seconds.
    own.is_quest = true;
    let restarted = restart(TargetFirmware::CURRENT, own, User::default());
    assert_eq!(restarted.0, seconds(10));
}

#[test]
fn the_restart_waits_for_the_report() {
    run(TargetFirmware::CURRENT, || {
        let mock = Mock::new();
        let services = connect(&mock, TargetFirmware::CURRENT);
        let control = BoardPowerControl::open(&services).unwrap();
        mock.serve(|_, _| Some(Answer::new().data(&[1])));
        let no_pad = |_| Err::<TestPad, _>(ddsf::DEVICE_CODE_NOT_FOUND);
        restart_on_button(&incident(config()), no_pad, &control);
        assert_eq!(now(), seconds(1));
    });
}
