// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The server in front of `sfdnsres`.

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use core::net::Ipv4Addr;
use core::slice::EscapeAscii;

use ams_os::Mutex;
use ams_results::sf;
use ams_results::sm::mitm::SHOULD_FORWARD_TO_SESSION;
use ams_sf::{
    AnyObject, ClientProcessId, Cmif, ForwardSession, InAutoSelectBuffer, InBuffer, Object,
    ObjectPool, OutAutoSelectBuffer, OutBuffer, Result, SendProcessId, Transfer, mitm_interface,
};
use ams_sm::{MitmProcessInfo, ServiceName};
use ams_socket::{Errno, HostError};

use crate::MAX_SESSIONS;
use crate::debug::write_log;
use crate::messages::{AddressInfo, LookupError, host_entry};
use crate::redirection;

pub(crate) const NAME: ServiceName = ServiceName::new("sfdnsres");

/// No name of a host or a service is longer.
const MAX_TEXT_SIZE: usize = 0x400;

mitm_interface! {
    pub trait IResolver(0x5935_F91A) => ResolverClient {
        /// Returns the error for the host, `errno` and the size of the answer.
        [2] fn get_host_by_name_request(
            &self,
            cancel_handle: u32,
            client: ClientProcessId,
            use_nsd_resolve: bool,
            name: InBuffer<'_>,
            host_entry: OutBuffer<'_>,
        ) -> Result<(u32, u32, u32)>;
        /// Returns `errno`, the error for the lookup and the size of the answer.
        [6] fn get_addr_info_request(
            &self,
            cancel_handle: u32,
            client: ClientProcessId,
            use_nsd_resolve: bool,
            node: InBuffer<'_>,
            service: InBuffer<'_>,
            hints: InBuffer<'_>,
            address_info: OutBuffer<'_>,
        ) -> Result<(u32, i32, u32)>;
        /// Returns the size of the answer, the error for the host and `errno`.
        [10, V5_0_0..] fn get_host_by_name_request_with_options(
            &self,
            client: ClientProcessId,
            name: InAutoSelectBuffer<'_>,
            host_entry: OutAutoSelectBuffer<'_>,
            options_version: u32,
            options: InAutoSelectBuffer<'_>,
            option_count: u32,
        ) -> Result<(u32, i32, i32)>;
        /// Returns the size of the answer, the errors for the lookup and for the host, and `errno`.
        [12, V5_0_0..] fn get_addr_info_request_with_options(
            &self,
            client: ClientProcessId,
            node: InBuffer<'_>,
            service: InBuffer<'_>,
            hints: InBuffer<'_>,
            address_info: OutAutoSelectBuffer<'_>,
            options_version: u32,
            options: InAutoSelectBuffer<'_>,
            option_count: u32,
        ) -> Result<(u32, i32, i32, i32)>;
        [16, V23_0_0..] fn report_telemetry(
            &self,
            client: ClientProcessId,
            telemetry: InBuffer<'_>,
            version: u32,
        ) -> Result;
        /// Starts a lookup, whose end signals the socket `descriptor`. Returns its ID, the error for
        /// the lookup and `errno`.
        [100, V23_0_0..] fn query_addr_info_request_with_options(
            &self,
            client: ClientProcessId,
            node: InAutoSelectBuffer<'_>,
            service: InAutoSelectBuffer<'_>,
            hints: InAutoSelectBuffer<'_>,
            descriptor: u32,
            options_version: u32,
            options: InAutoSelectBuffer<'_>,
            option_count: u32,
        ) -> Result<(u32, i32, i32)>;
        /// Returns the size of the answer, the error for the lookup and `errno`.
        [102, V23_0_0..] fn fetch_addr_info_request_with_options(
            &self,
            client: ClientProcessId,
            query_id: u32,
            version: u32,
            address_info: OutAutoSelectBuffer<'_>,
        ) -> Result<(u32, i32, i32)>;
        [104, V23_0_0..] fn cancel_query(&self, client: ClientProcessId, query_id: u32) -> Result;
        /// Loads the hosts file again. Homebrew can use this after a change.
        [65000] fn atmosphere_reload_hosts_file(&self) -> Result;
    }
}

type Answer = core::result::Result<Vec<u8>, LookupError>;

/// The answers of lookups that the real service still works on, by their IDs.
#[doc(alias = "g_ares_addr_info_queries")]
static QUERIES: Mutex<BTreeMap<u32, Answer>> = Mutex::new(BTreeMap::new());

#[doc(alias = "ResolverImpl")]
struct Service {
    real: Object<ForwardSession>,
    client: MitmProcessInfo,
}

/// Returns a text up to its zero, or `None` if the client sent none.
fn text<M: Transfer>(buffer: &InBuffer<'_, M>) -> Option<Vec<u8>> {
    if buffer.is_empty() {
        return None;
    }
    let mut text = vec![0; buffer.len().min(MAX_TEXT_SIZE)];
    buffer.copy_to(&mut text);
    if let Some(len) = text.iter().position(|&byte| byte == 0) {
        text.truncate(len);
    }
    Some(text)
}

/// Returns a text for the log.
fn printed(text: Option<&[u8]>) -> EscapeAscii<'_> {
    text.unwrap_or(b"(null)").escape_ascii()
}

/// Copies a buffer of any size. Without so much memory the request goes to the real service.
fn copy<M: Transfer>(buffer: &InBuffer<'_, M>) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let reserved = bytes.try_reserve_exact(buffer.len());
    reserved.map_err(|_| SHOULD_FORWARD_TO_SESSION)?;
    bytes.resize(buffer.len(), 0);
    buffer.copy_to(&mut bytes);
    Ok(bytes)
}

/// Returns the port for a service, which has to be a number.
fn port(service: &[u8]) -> core::result::Result<u16, LookupError> {
    service.iter().try_fold(0u16, |port, byte| match byte {
        b'0'..=b'9' => Ok(port.wrapping_mul(10).wrapping_add(u16::from(byte - b'0'))),
        _ => Err(LookupError::Service),
    })
}

/// Fills the memory of the client. Returns the size of the answer, the error for the lookup and
/// `errno`.
fn reply<M: Transfer>(buffer: &mut OutBuffer<'_, M>, answer: Answer) -> (u32, i32, i32) {
    buffer.fill(0);
    match answer {
        Ok(message) if message.len() <= buffer.len() => (buffer.copy_from(&message) as u32, 0, 0),
        Ok(_) => (0, LookupError::Memory as i32, Errno::ENOSPC.0 as i32),
        Err(error) => (0, error as i32, 0),
    }
}

impl Service {
    fn real(&self) -> ResolverClient<Object<ForwardSession>> {
        self.real.clone().into()
    }

    fn log(&self, text: core::fmt::Arguments<'_>) {
        write_log(format_args!("[{:016x}]: {text}\n", self.client.program_id));
    }

    /// Returns the host that the client wants, with its new address and the port of the service.
    fn redirect(
        &self,
        command: &str,
        action: &str,
        host: Option<Vec<u8>>,
        service: Option<Vec<u8>>,
    ) -> Result<(Vec<u8>, Ipv4Addr, core::result::Result<u16, LookupError>)> {
        self.log(format_args!(
            "{command}({}, {})",
            printed(host.as_deref()),
            printed(service.as_deref())
        ));
        let host = host.ok_or(SHOULD_FORWARD_TO_SESSION)?;
        let address = redirection::find(&host).ok_or(SHOULD_FORWARD_TO_SESSION)?;
        let port = port(&service.unwrap_or_default());
        self.log(format_args!(
            "{action} {}:{} to {address}",
            printed(Some(&host)),
            port.unwrap_or_default()
        ));
        Ok((host, address, port))
    }

    /// Returns the size of the answer, the error for the host and `errno`.
    fn host_by_name<M: Transfer>(
        &self,
        command: &str,
        name: &InBuffer<'_, M>,
        output: &mut OutBuffer<'_, M>,
    ) -> Result<(u32, i32, i32)> {
        let host = text(name);
        self.log(format_args!("{command}({})", printed(host.as_deref())));
        let host = host.ok_or(SHOULD_FORWARD_TO_SESSION)?;
        let address = redirection::find(&host).ok_or(SHOULD_FORWARD_TO_SESSION)?;
        self.log(format_args!(
            "Redirecting {} to {address}",
            printed(Some(&host))
        ));
        Ok(match host_entry(&host, address, output.len()) {
            Some(message) => (output.copy_from(&message) as u32, 0, 0),
            None => (0, HostError::NETDB_INTERNAL.0, Errno::ENOSPC.0 as i32),
        })
    }

    fn address_info(
        &self,
        command: &str,
        node: &InBuffer<'_>,
        service: &InBuffer<'_>,
        hints: &InBuffer<'_>,
    ) -> Result<Answer> {
        let (_, address, port) =
            self.redirect(command, "Redirecting", text(node), text(service))?;
        let answer = || {
            let port = port?;
            let mut entries = match hints.is_empty() {
                true => vec![AddressInfo::default()],
                false => {
                    let hints = copy(hints).map_err(|_| LookupError::Memory)?;
                    AddressInfo::read_list(&hints).ok_or(LookupError::Fail)?
                }
            };
            entries[0].redirect(address, port)?;
            Ok(AddressInfo::write_list(&entries))
        };
        Ok(answer())
    }
}

impl IResolver for Service {
    fn get_host_by_name_request(
        &self,
        _: u32,
        _: ClientProcessId,
        _: bool,
        name: InBuffer<'_>,
        mut host_entry: OutBuffer<'_>,
    ) -> Result<(u32, u32, u32)> {
        let (size, host_error, errno) =
            self.host_by_name("GetHostByNameRequest", &name, &mut host_entry)?;
        Ok((host_error as u32, errno as u32, size))
    }

    fn get_addr_info_request(
        &self,
        _: u32,
        _: ClientProcessId,
        _: bool,
        node: InBuffer<'_>,
        service: InBuffer<'_>,
        hints: InBuffer<'_>,
        mut address_info: OutBuffer<'_>,
    ) -> Result<(u32, i32, u32)> {
        let answer = self.address_info("GetAddrInfoRequest", &node, &service, &hints)?;
        let (size, error, errno) = reply(&mut address_info, answer);
        Ok((errno as u32, error, size))
    }

    fn get_host_by_name_request_with_options(
        &self,
        _: ClientProcessId,
        name: InAutoSelectBuffer<'_>,
        mut host_entry: OutAutoSelectBuffer<'_>,
        _: u32,
        _: InAutoSelectBuffer<'_>,
        _: u32,
    ) -> Result<(u32, i32, i32)> {
        self.host_by_name("GetHostByNameRequestWithOptions", &name, &mut host_entry)
    }

    fn get_addr_info_request_with_options(
        &self,
        _: ClientProcessId,
        node: InBuffer<'_>,
        service: InBuffer<'_>,
        hints: InBuffer<'_>,
        mut address_info: OutAutoSelectBuffer<'_>,
        _: u32,
        _: InAutoSelectBuffer<'_>,
        _: u32,
    ) -> Result<(u32, i32, i32, i32)> {
        let command = "GetAddrInfoRequestWithOptions";
        let answer = self.address_info(command, &node, &service, &hints)?;
        let (size, error, errno) = reply(&mut address_info, answer);
        Ok((size, error, 0, errno))
    }

    fn report_telemetry(&self, _: ClientProcessId, _: InBuffer<'_>, _: u32) -> Result {
        Ok(())
    }

    fn query_addr_info_request_with_options(
        &self,
        _: ClientProcessId,
        node: InAutoSelectBuffer<'_>,
        service: InAutoSelectBuffer<'_>,
        hints: InAutoSelectBuffer<'_>,
        descriptor: u32,
        options_version: u32,
        options: InAutoSelectBuffer<'_>,
        option_count: u32,
    ) -> Result<(u32, i32, i32)> {
        let (host, address, port) = self.redirect(
            "QueryAddrInfoRequestWithOptions",
            "Queueing query for redirecting",
            text(&node),
            text(&service),
        )?;
        let copied_hints = copy(&hints)?;
        let answer = || {
            let port = port?;
            let mut entry = match hints.is_empty() {
                true => AddressInfo::default(),
                false => AddressInfo::read_hints(&copied_hints).ok_or(LookupError::Fail)?,
            };
            entry.redirect(address, port)?;
            Ok(AddressInfo::write_list(&[entry.with_name(&host)]))
        };
        let answer = answer();

        // Only the real service can signal the socket at the end. The answer does not matter.
        let result = self.real().query_addr_info_request_with_options(
            SendProcessId,
            &copy(&node)?,
            &copy(&service)?,
            &copied_hints,
            descriptor,
            options_version,
            &copy(&options)?,
            option_count,
        )?;
        let (query_id, error, errno) = result;
        if (error, errno) == (0, 0) {
            QUERIES.lock().insert(query_id, answer);
            self.log(format_args!("Queued query with id {query_id:#x}"));
        } else {
            // The client tries again later.
            self.log(format_args!("Dropping last query, queue is full"));
        }
        Ok(result)
    }

    fn fetch_addr_info_request_with_options(
        &self,
        _: ClientProcessId,
        query_id: u32,
        version: u32,
        mut address_info: OutAutoSelectBuffer<'_>,
    ) -> Result<(u32, i32, i32)> {
        self.log(format_args!(
            "FetchAddrInfoRequestWithOptions({query_id:#x})"
        ));
        let answer = QUERIES.lock().remove(&query_id);
        let answer = answer.ok_or(SHOULD_FORWARD_TO_SESSION)?;
        // The real service has to clear the signal of the socket. It fails without memory for its
        // answer, but this one counts.
        let _ = self.real().fetch_addr_info_request_with_options(
            SendProcessId,
            query_id,
            version,
            &mut [],
        );
        let result = reply(&mut address_info, answer);
        self.log(format_args!(
            "Dequeued query {query_id:#x} with size {:#x}",
            result.0
        ));
        Ok(result)
    }

    fn cancel_query(&self, _: ClientProcessId, query_id: u32) -> Result {
        self.log(format_args!("CancelQuery({query_id:#x})"));
        let answer = QUERIES.lock().remove(&query_id);
        answer.ok_or(SHOULD_FORWARD_TO_SESSION)?.ok();
        self.log(format_args!("Cancelled query {query_id:#x}"));
        let _ = self.real().cancel_query(SendProcessId, query_id);
        Ok(())
    }

    fn atmosphere_reload_hosts_file(&self) -> Result {
        redirection::load();
        Ok(())
    }
}

#[doc(alias = "OnNeedsToAccept")]
pub(crate) fn accept() -> Result<(AnyObject<Cmif>, Object<ForwardSession>)> {
    static FORWARDS: ObjectPool<ForwardSession, MAX_SESSIONS> = ObjectPool::new();
    static SERVICES: ObjectPool<Service, MAX_SESSIONS> = ObjectPool::new();
    let (client, real) = ams_mitm::acknowledge(NAME, &FORWARDS)?;
    let service = Service {
        real: real.clone(),
        client,
    };
    let service: Object<dyn IResolver> = SERVICES
        .insert(service)
        .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
    Ok((service.into(), real))
}
