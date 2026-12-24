// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Adubbz

//! The way through the menus: every button, every error, and the way back.

mod common;

use ams_daybreak::Daybreak;
use common::{App, Console, information, system_version, validation};
use nx_services::hid::NpadButton;
use nx_sf::ResultCode;
use nx_sf::result::LibnxError;

const A: NpadButton = NpadButton::A;
const B: NpadButton = NpadButton::B;
const DOWN: NpadButton = NpadButton::DOWN;
const UP: NpadButton = NpadButton::UP;
const LEFT: NpadButton = NpadButton::LEFT;
const RIGHT: NpadButton = NpadButton::RIGHT;

const READY: &str = "Ready to begin update installation";
const PROCEED: &str = "Are you sure you want to proceed?";

/// Opens the menu that validates the update, and lets it finish.
fn validated(console: &Console) -> App {
    let mut app = App::start_with(console, Some("/update/"));
    app.wait();
    app
}

/// Opens the menu that installs the update, without exFAT.
fn installing(console: &Console) -> App {
    let mut app = validated(console);
    app.press(A);
    app.press(A);
    if app.shows("Select driver variant") {
        app.press(A);
    }
    app.assert_shows(READY);
    console.calls();
    app.press(A);
    app.assert_shows("Installing update");
    app
}

fn set_config(console: &Console, item: u32, value: Result<u64, u32>) {
    console.state.borrow_mut().config.insert(item, value);
}

#[test]
fn an_error_opens_when_the_app_cannot_run() {
    let assert_exits = |console: &Console, title: &str, text: &str| {
        for button in [A, B] {
            let mut app = App::start_with(console, Some("/update/"));
            app.assert_shows(title);
            app.assert_shows(text);
            app.assert_selected("Exit");
            app.press(DOWN);
            assert!(!app.is_exit_requested());
            app.press(button);
            assert!(app.is_exit_requested());
        }
        assert!(console.calls().is_empty());
    };

    let console = Console::new();
    set_config(&console, 65000, Err(0x2E8));
    let text = "Daybreak requires Atmosphere to be installed.";
    assert_exits(&console, "Atmosphere not found", text);
    App::start(&console).assert_shows("Result: 0x000002e8");

    // The last version without the service.
    set_config(&console, 65000, Ok(0x000D_FF00_0000_0000));
    let text = "Daybreak requires Atmosphere 0.14.0 or later.";
    assert_exits(&console, "Outdated Atmosphere version", text);

    set_config(&console, 65000, Ok(0x000E_0000_0000_0000));
    App::start(&console).assert_shows("Daybreak");
    console.state.borrow_mut().is_nso = true;
    let text = "Please launch Daybreak via the Homebrew menu.";
    assert_exits(&console, "Unsupported Environment", text);
}

#[test]
fn the_app_ends_without_the_service() {
    let console = Console::new();
    console.fail("connect", 0xE15);
    let error = Daybreak::new(console, None).unwrap_err();
    assert_eq!(error, ResultCode::from_raw(0xE15));
}

#[test]
fn the_main_menu_installs_or_exits() {
    let console = Console::new();
    let mut app = App::start(&console);
    app.assert_shows("Daybreak");
    app.assert_selected("Install");
    // There is nothing beyond the ends.
    app.press(UP);
    app.assert_selected("Install");
    app.press(DOWN);
    app.press(DOWN);
    app.assert_selected("Exit");
    assert!(!app.is_exit_requested());
    app.press(A);
    assert!(app.is_exit_requested());

    let mut app = App::start(&console);
    app.press(B);
    assert!(app.is_exit_requested());

    let mut app = App::start(&console);
    app.press(A);
    app.assert_shows("Select an update directory");
    app.press(B);
    app.assert_shows("Daybreak");
    assert!(!app.is_exit_requested());
}

#[test]
fn a_touch_selects_a_button_and_the_next_one_presses_it() {
    let mut app = App::start(&Console::new());
    // Just outside of the button.
    app.tap(459, 400);
    app.tap(820, 400);
    app.tap(500, 399);
    app.assert_selected("Install");
    app.tap(460, 400);
    app.assert_selected("Exit");
    assert!(!app.is_exit_requested());
    app.tap(819, 459);
    assert!(app.is_exit_requested());

    // A finger that stays on the screen counts once, also from the beginning.
    let mut app = App::start(&Console::new());
    app.touch(&[[500, 430]]);
    for _ in 0..3 {
        app.touch(&[[500, 430]]);
    }
    app.assert_selected("Exit");
    assert!(!app.is_exit_requested());
    // The second finger can touch a button as well.
    app.wait();
    app.touch(&[[0, 0], [500, 350]]);
    app.assert_selected("Install");
}

#[test]
fn unknown_hardware_is_an_error() {
    for (item, text) in [
        (5, "Failed to get hardware type."),
        (65004, "Failed to check RCM bug status."),
        (65007, "Failed to check emuMMC status."),
    ] {
        let console = Console::new();
        set_config(&console, item, Err(0x1234));
        let mut app = App::start(&console);
        app.press(A);
        app.assert_shows("An error has occurred");
        app.assert_shows(text);
        app.assert_shows("Result: 0x00001234");
        app.press(A);
        assert!(app.is_exit_requested());
    }
}

#[test]
fn patched_consoles_get_a_warning() {
    for (hardware, has_patch, emummc, is_risky) in [
        (0, 1, 0, true),
        (1, 1, 0, true),
        (2, 1, 0, false),
        (0, 0, 0, false),
        (0, 1, 1, false),
    ] {
        let console = Console::new();
        set_config(&console, 5, Ok(hardware));
        set_config(&console, 65004, Ok(has_patch));
        set_config(&console, 65007, Ok(emummc));
        let mut app = App::start(&console);
        app.press(A);
        assert_eq!(app.shows("Warning: Patched unit detected"), is_risky);
        assert_eq!(app.shows("Select an update directory"), !is_risky);
        if !is_risky {
            continue;
        }
        app.assert_shows("You may burn fuses or render your switch inoperable.");
        app.assert_selected("Continue");
        app.press(B);
        app.assert_shows("Daybreak");
        app.press(A);
        app.press(LEFT);
        app.assert_selected("Back");
        app.press(A);
        app.assert_shows("Daybreak");
        app.press(A);
        app.press(A);
        app.assert_shows("Select an update directory");
        // The warning does not come again on the way back.
        app.press(B);
        app.assert_shows("Daybreak");
    }
}

#[test]
fn a_folder_without_folders_is_an_update() {
    let console = Console::new();
    let mut app = App::start(&console);
    app.press(A);
    app.assert_selected("switch");
    app.press(A);
    app.assert_selected("a");
    app.press(B);
    app.assert_selected("switch");
    app.press(DOWN);
    app.assert_selected("update");
    // From the last one to the first one, and back.
    app.press(DOWN);
    app.assert_selected("switch");
    app.press(UP);
    app.assert_selected("update");
    assert!(console.calls().is_empty());
    app.press(A);
    app.assert_shows("Update information");
    app.assert_shows("Directory /update/");
    assert_eq!(console.calls(), ["information /update/"]);
    app.press(B);
    app.assert_selected("update");
}

#[test]
fn an_sd_card_without_folders_has_nothing_to_open() {
    let console = Console::new();
    console.state.borrow_mut().folders.clear();
    let mut app = App::start(&console);
    app.press(A);
    for button in [A, UP, DOWN, A] {
        app.press(button);
        app.assert_shows("Select an update directory");
    }
}

#[test]
fn an_sd_card_that_cannot_be_read_ends_the_app() {
    let console = Console::new();
    let mut app = App::start(&console);
    console.fail("folders", 0x202);
    let error = ResultCode::from_raw(0x202);
    assert_eq!(app.step(A, &[]), Err(error));

    let console = Console::new();
    let mut app = App::start(&console);
    app.press(A);
    console.fail("folders", 0x202);
    assert_eq!(app.step(A, &[]), Err(error));
}

/// The name of a folder in [`long_list`]. The length makes the names different on the screen.
fn folder(index: usize) -> String {
    "a".repeat(index + 1)
}

/// Opens a list with 30 folders. Eleven of them are visible, with 50 pixels for each from 120 on.
fn long_list() -> App {
    let console = Console::new();
    let names = (0..30).rev().map(folder);
    console
        .state
        .borrow_mut()
        .folders
        .insert("/".into(), names.collect());
    let mut app = App::start(&console);
    app.press(A);
    app
}

#[test]
fn a_tap_selects_a_folder_and_the_next_one_opens_it() {
    let mut app = long_list();
    app.assert_selected(&folder(0));
    app.tap(600, 240);
    app.assert_selected(&folder(2));
    // Between two folders, and next to them.
    app.tap(600, 215);
    app.tap(69, 140);
    app.tap(1141, 140);
    app.assert_selected(&folder(2));
    // It only opens when the finger leaves the screen.
    app.touch(&[[600, 240]]);
    app.touch(&[[605, 245]]);
    app.assert_shows("Select an update directory");
    app.wait();
    app.assert_shows("Directory /aaa/");
}

#[test]
fn a_finger_that_moves_away_does_not_open_a_folder() {
    let mut app = long_list();
    app.touch(&[[600, 140]]);
    app.touch(&[[600, 165]]);
    app.touch(&[[600, 140]]);
    app.wait();
    app.assert_selected(&folder(0));
    app.assert_shows("Select an update directory");
}

#[test]
fn a_finger_scrolls_the_list() {
    let mut app = long_list();
    let drag = |app: &mut App, from: u32, to: u32| {
        app.touch(&[[600, from]]);
        app.touch(&[[600, to]]);
        app.wait();
    };
    // The list moves up by 100 pixels.
    drag(&mut app, 500, 400);
    app.tap(600, 140);
    app.assert_selected(&folder(2));
    // It ends with the last folder at the bottom.
    drag(&mut app, 700, 0);
    drag(&mut app, 700, 0);
    app.tap(600, 640);
    app.assert_selected(&folder(29));
    drag(&mut app, 0, 700);
    drag(&mut app, 0, 700);
    app.tap(600, 190);
    app.assert_selected(&folder(1));
    // The finger selects a folder, and then moves it out of the list. The buttons scroll back.
    drag(&mut app, 500, 100);
    app.press(UP);
    app.assert_selected(&folder(6));
    app.tap(600, 190);
    app.assert_selected(&folder(7));
}

#[test]
fn a_folder_without_an_update_only_has_a_way_back() {
    let console = Console::new();
    console.fail("information", 0x1A405);
    let mut app = validated(&console);
    app.assert_shows("No update found in folder.");
    app.assert_shows("Ensure your ncas are named correctly!");
    app.assert_shows("Result: 0x0001a405");
    app.assert_selected("Back");
    app.assert_disabled("Continue");
    app.press(RIGHT);
    app.assert_selected("Back");
    app.press(A);
    app.assert_shows("Daybreak");
    assert_eq!(console.calls(), ["information /update/"]);

    console.fail("information", 0x805);
    let mut app = validated(&console);
    app.assert_shows("Failed to get update information.");
    app.assert_shows("Result: 0x00000805");
    app.press(B);
    app.assert_shows("Daybreak");
}

#[test]
fn a_valid_update_can_be_installed() {
    let console = Console::new();
    let mut app = App::start_with(&console, Some("/update/"));
    app.assert_shows("Directory /update/");
    app.assert_shows("- Version: 18.1.0");
    app.assert_shows("- exFAT: Supported");
    app.assert_shows("- Firmware variations: 2");
    app.assert_shows("Validating update, this may take a moment...");
    app.assert_disabled("Back");
    app.assert_disabled("Continue");
    // The text is on the screen before the validation starts.
    assert_eq!(console.calls(), ["information /update/"]);
    app.wait();
    assert_eq!(console.calls(), ["validate /update/"]);
    app.assert_shows("Update is valid!");
    app.assert_selected("Continue");
    app.wait();
    assert!(console.calls().is_empty());
    app.press(LEFT);
    app.assert_selected("Back");
    app.press(RIGHT);
    app.press(A);
    app.assert_shows("Select settings mode");
}

#[test]
fn an_invalid_update_shows_what_is_missing() {
    let console = Console::new();
    let version = system_version(18, 1, 0);
    console.state.borrow_mut().validation = validation(0x805, 0, version);
    console.state.borrow_mut().information = information(version, false, 0);
    let mut app = validated(&console);
    app.assert_shows("- exFAT: Unsupported");
    app.assert_shows("Validation failed with result: 0x00000805");
    app.assert_shows("Missing content:");
    app.assert_shows("- Program id: 0100000000000819");
    app.assert_shows("- Content id: a0a1a2a3a4a5a6a7a8a9aaabacadaeaf");
    app.assert_selected("Back");
    app.assert_disabled("Continue");
    app.press(A);
    app.assert_shows("Daybreak");
}

#[test]
fn a_failed_validation_starts_again() {
    let console = Console::new();
    console.fail("validate", 0x1234);
    let mut app = validated(&console);
    app.assert_shows("Failed to validate update.");
    app.assert_shows("Result: 0x00001234");
    app.assert_disabled("Back");
    // The text about it does not grow without an end.
    for _ in 0..200 {
        app.wait();
    }
    assert_eq!(console.calls().len(), 202);
    console.state.borrow_mut().errors.clear();
    app.wait();
    app.assert_selected("Continue");
    app.press(B);
    app.assert_shows("Daybreak");
}

#[test]
fn an_update_without_valid_ex_fat_gets_a_warning() {
    let console = Console::new();
    console.state.borrow_mut().validation = validation(0, 0x805, 0);
    let mut app = validated(&console);
    app.assert_shows("Update is valid!");
    app.assert_shows("exFAT Validation failed with result: 0x00000805");
    app.press(A);
    app.assert_shows("Warning: exFAT firmware is missing or corrupt");
    app.assert_shows(PROCEED);
    app.press(B);
    app.assert_shows("Update information");
    app.press(A);
    app.press(A);
    app.assert_shows("Select settings mode");
    // Without the question about exFAT.
    app.press(A);
    app.assert_shows(READY);
}

#[test]
fn an_update_that_is_too_new_gets_a_warning() {
    let too_new = "Warning: firmware is too new and not known to be supported";
    let console = Console::new();
    let version = system_version(19, 0, 1);
    console.state.borrow_mut().validation = validation(0, 0x805, version);
    let mut app = validated(&console);
    app.press(A);
    app.assert_shows(too_new);
    app.assert_shows(PROCEED);
    app.press(A);
    app.assert_shows("Warning: exFAT firmware is missing or corrupt");
    app.press(A);
    app.assert_shows("Select settings mode");
    app.press(B);
    app.assert_shows("Update information");

    // Supported, or an old Atmosphere that does not tell what it supports.
    for value in [Ok(0x1300_0100), Err(0x1234)] {
        set_config(&console, 65011, value);
        let mut app = validated(&console);
        app.press(A);
        assert!(!app.shows(too_new));
    }
}

#[test]
fn a_factory_reset_needs_a_confirmation() {
    let console = Console::new();
    let mut app = validated(&console);
    app.press(A);
    app.assert_selected("Preserve settings");
    app.press(LEFT);
    app.assert_selected("Reset to factory settings");
    app.press(A);
    app.assert_shows("Warning: Factory reset selected");
    app.assert_shows("Saves and installed games will be permanently deleted.");
    app.press(B);
    app.assert_selected("Reset to factory settings");
    app.press(A);
    app.press(A);
    app.assert_shows("Select driver variant");
    app.press(B);
    app.assert_shows("Select settings mode");
}

#[test]
fn the_installed_driver_is_the_default() {
    for (is_supported, selected, with_ex_fat) in [
        (false, "Install (FAT32)", 0),
        (true, "Install (FAT32 + exFAT)", 1),
    ] {
        let console = Console::new();
        console.state.borrow_mut().is_ex_fat_supported = is_supported;
        let mut app = validated(&console);
        app.press(A);
        app.press(A);
        app.assert_selected(selected);
        app.press(A);
        app.assert_shows(READY);
        app.assert_shows(PROCEED);
        app.press(B);
        app.assert_selected(selected);
        app.press(A);
        app.press(A);
        app.wait();
        let setup = format!("setup 100000 /update/ {with_ex_fat}");
        assert!(console.calls().contains(&setup));
    }
}

#[test]
fn an_installation_goes_from_setup_to_reboot() {
    let console = Console::new();
    let mut app = installing(&console);
    app.assert_shows("0% complete");
    app.assert_disabled("Shutdown");
    app.assert_disabled("Reboot");
    // The window is on the screen before the first step.
    assert!(console.calls().is_empty());
    app.wait();
    app.assert_shows("Beginning update setup...");
    app.assert_shows("Update setup complete.");
    assert_eq!(console.calls(), ["setup 100000 /update/ 0"]);
    app.wait();
    app.assert_shows("Preparing update...");
    assert_eq!(console.calls(), ["prepare"]);

    console.state.borrow_mut().progress = [1, 4];
    app.wait();
    app.assert_shows("25% complete");
    // There is no way back anymore.
    app.press(B);
    app.press(A);
    app.assert_shows("Installing update");
    console.state.borrow_mut().progress = [5, 0];
    app.wait();
    app.assert_shows("0% complete");

    console.state.borrow_mut().wait = 0;
    console.state.borrow_mut().is_prepared = true;
    app.wait();
    app.assert_shows("Update preparation complete.");
    app.assert_shows("Applying update...");
    assert!(console.calls().is_empty());
    app.wait();
    app.assert_shows("Update applied successfully.");
    assert_eq!(console.calls(), ["apply"]);

    app.assert_selected("Reboot");
    app.press(LEFT);
    app.assert_selected("Shutdown");
    app.press(A);
    assert_eq!(console.calls(), ["shutdown"]);
    app.press(RIGHT);
    app.press(A);
    assert_eq!(console.calls(), ["reboot"]);
    // The operation is only canceled at the end of the app.
    drop(app);
    assert_eq!(console.calls(), ["cancel"]);
}

#[test]
fn every_failed_step_ends_the_installation() {
    for (name, text) in [
        ("setup", "Failed to setup update."),
        ("prepare", "Failed to request update preparation."),
        ("wait", "Failed to check update preparation result."),
        ("get", "Failed to prepare update."),
        ("prepared", "Failed to check if update has been prepared."),
        ("progress", "Failed to check update progress."),
        ("apply", "Failed to apply update."),
    ] {
        let console = Console::new();
        let mut app = installing(&console);
        match name {
            "wait" => console.state.borrow_mut().wait = 0x1234,
            _ => console.fail(name, 0x1234),
        }
        if name == "get" || name == "apply" {
            console.state.borrow_mut().wait = 0;
        }
        console.state.borrow_mut().is_prepared = name == "apply";
        for _ in 0..6 {
            app.wait();
        }
        app.assert_shows(text);
        app.assert_shows("Result: 0x00001234");
        app.assert_selected("Reboot");
        assert!(!app.shows("Update applied successfully."));
        console.calls();
        app.wait();
        assert!(console.calls().is_empty(), "{name} runs again");
    }
}

#[test]
fn a_factory_reset_comes_after_the_update() {
    let old_system = LibnxError::IncompatSysVer.code().raw();
    let success = "Successfully reset to factory settings.";
    let refurbishment = "Failed to reset to factory settings for refurbishment.";
    let factory = "Failed to reset to factory settings.";
    for (errors, calls, text) in [
        ([0, 0], ["refurbishment"].as_slice(), success),
        ([old_system, 0], &["refurbishment", "factory"], success),
        ([0x1234, 0], &["refurbishment"], refurbishment),
        ([old_system, 0x1234], &["refurbishment", "factory"], factory),
    ] {
        let console = Console::new();
        for (name, code) in ["refurbishment", "factory"].into_iter().zip(errors) {
            if code != 0 {
                console.fail(name, code);
            }
        }
        console.state.borrow_mut().is_prepared = true;
        let mut app = validated(&console);
        app.press(A);
        app.press(LEFT);
        for _ in 0..4 {
            app.press(A);
        }
        app.assert_shows("Installing update");
        for _ in 0..4 {
            app.wait();
        }
        app.assert_shows("Update applied successfully.");
        app.assert_shows(text);
        app.assert_selected("Reboot");
        let log = console.calls();
        let start = log.iter().position(|call| call == "apply").unwrap();
        assert_eq!(log[start + 1..], *calls);
    }
}
