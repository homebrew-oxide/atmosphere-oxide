// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Loads the hosts file.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::{format, vec};
use core::fmt::{self, Write};
use core::net::Ipv4Addr;

use ams_diag::log;
use ams_fs::{CreateOption, OpenMode, Path, ReadOption, WriteOption};
use ams_mitm_core::{console, sd_card, settings};
use ams_nsd::EnvironmentIdentifier;
use ams_os::Mutex;
use ams_results::{Result, fs};

use crate::Redirections;
use crate::debug::FOLDER as LOG_FOLDER;

const LOG_PATH: Path<'static> = Path::from_static("/atmosphere/logs/dns_mitm_startup.log");
const HOSTS_FOLDER: Path<'static> = Path::from_static("/atmosphere/hosts");
const DEFAULT_PATH: Path<'static> = Path::from_static("/atmosphere/hosts/default.txt");

#[doc(alias = "DefaultHostsFile")]
const DEFAULT_HOSTS: &str = "\
# Nintendo telemetry servers
127.0.0.1 receive-%.dg.srv.nintendo.net receive-%.er.srv.nintendo.net
";

const MAX_FILE_SIZE: i64 = 0x7FFF;

#[doc(alias = "g_redirection_list")]
static REDIRECTIONS: Mutex<Redirections> = Mutex::new(Redirections::new());

/// The text for the file with the log.
#[derive(Default)]
struct StartupLog(String);

impl StartupLog {
    fn add(&mut self, text: fmt::Arguments<'_>) {
        let _ = self.0.write_fmt(text);
    }

    fn save(&self) -> Result {
        let file_system = sd_card::file_system()?;
        // An error that matters comes back when the file is opened.
        let _ = file_system.create_directory(LOG_FOLDER);
        sd_card::save(&*file_system, LOG_PATH, self.0.as_bytes()).map(drop)
    }
}

#[doc(alias = "GetEnvironmentIdentifierFromSettings")]
fn environment() -> &'static str {
    let (name, key) = EnvironmentIdentifier::SETTING;
    let mut value = [0; 8];
    let size = settings::read_item(name.as_bytes(), key.as_bytes(), &mut value).unwrap_or(0);
    EnvironmentIdentifier::from_setting(&value[..size])
        .unwrap_or_else(|| {
            log!("the setting {name}!{key} is not valid");
            EnvironmentIdentifier::PRODUCT
        })
        .as_str()
}

fn create_default_file() -> Result {
    let file_system = sd_card::file_system()?;
    // An error that matters comes back when the file is created.
    let _ = file_system.create_directory(HOSTS_FOLDER);
    // This fails if there is a file that could not be opened before, so nothing gets lost.
    file_system.create_file(
        DEFAULT_PATH,
        DEFAULT_HOSTS.len() as i64,
        CreateOption::empty(),
    )?;
    let file = file_system.open_file(DEFAULT_PATH, OpenMode::READ_WRITE)?;
    file.write(0, DEFAULT_HOSTS.as_bytes(), WriteOption::FLUSH)
}

/// Returns the path in the folder of Atmosphere.
#[doc(alias = "SelectHostsFile")]
fn select_file(log: &mut StartupLog) -> Cow<'static, str> {
    log.add(format_args!("Selecting hosts file...\n"));
    let candidates: Vec<Cow<'static, str>> = match console().emummc() {
        Some(emummc) => vec![
            format!("/hosts/emummc_{:04x}.txt", emummc.id()).into(),
            "/hosts/emummc.txt".into(),
        ],
        None => vec!["/hosts/sysmmc.txt".into()],
    };
    for path in candidates {
        if sd_card::atmosphere_path(&path).is_ok_and(|path| sd_card::has_file(path.as_path())) {
            return path;
        }
        log.add(format_args!(
            "Skipping {path} because it does not exist...\n"
        ));
    }
    "/hosts/default.txt".into()
}

fn read_file(path: &str) -> Result<Vec<u8>> {
    let path = sd_card::atmosphere_path(path)?;
    let file = sd_card::file_system()?.open_file(path.as_path(), OpenMode::READ)?;
    let size = file.size()?;
    if size > MAX_FILE_SIZE {
        return Err(fs::OUT_OF_RANGE);
    }
    let mut text = vec![0; size as usize];
    let size = file.read(0, &mut text, ReadOption::empty())?;
    text.truncate(size);
    Ok(text)
}

/// Loads the hosts file again. Errors only go to the logs, and the defaults still count then.
#[doc(alias = "InitializeResolverRedirections")]
pub(crate) fn load() {
    let mut log = StartupLog::default();
    let mut redirections = Redirections::new();
    let environment = environment();
    log.add(format_args!("DNS Mitm:\n"));
    if !sd_card::has_file(DEFAULT_PATH) {
        log.add(format_args!(
            "Creating /hosts/default.txt because it does not exist.\n"
        ));
        if let Err(error) = create_default_file() {
            log.add(format_args!("Cannot create it: {error}\n"));
        }
    }
    if settings::is_enabled("add_defaults_to_dns_hosts") {
        log.add(format_args!("Adding defaults to redirection list.\n"));
        redirections.add_file(DEFAULT_HOSTS.as_bytes(), environment);
    }

    let path = select_file(&mut log);
    log.add(format_args!("Selected {path}\n"));
    match read_file(&path) {
        Ok(text) => redirections.add_file(&text, environment),
        Err(error) => log.add(format_args!("Cannot read it: {error}\n")),
    }

    log.add(format_args!("Redirections:\n"));
    for (host, address) in redirections.iter() {
        let host = String::from_utf8_lossy(host);
        log.add(format_args!("    `{host}` -> {address}\n"));
    }
    *REDIRECTIONS.lock() = redirections;
    if let Err(error) = log.save() {
        log!("cannot write dns_mitm_startup.log: {error}");
    }
}

/// Returns the address for a host that the user redirects.
#[doc(alias = "GetRedirectedHostByName")]
pub(crate) fn find(host: &[u8]) -> Option<Ipv4Addr> {
    REDIRECTIONS.lock().find(host)
}
