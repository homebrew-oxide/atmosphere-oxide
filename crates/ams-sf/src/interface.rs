// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_common::TargetFirmware;
use ams_results::{Result, sf};

use crate::client::Connection;
use crate::{cmif, tipc};

/// How the messages of an interface look.
pub trait Protocol: Sized + 'static {
    /// A request that a server is working on.
    #[doc(hidden)]
    type Call<'a>;
}

/// The common protocol, with domains, objects and every kind of buffer.
#[derive(Clone, Copy, Debug)]
pub enum Cmif {}

impl Protocol for Cmif {
    type Call<'a> = cmif::Call<'a>;
}

/// The small protocol of the service manager and some other early services.
#[derive(Clone, Copy, Debug)]
pub enum Tipc {}

impl Protocol for Tipc {
    type Call<'a> = tipc::Call<'a>;
}

/// The commands of a trait object, such as `dyn IFile`.
///
/// Use [`interface!`](crate::interface) or [`tipc_interface!`](crate::tipc_interface) to implement
/// this.
#[doc(alias = "IServiceObject")]
#[doc(alias = "ServiceObjectTraits")]
pub trait Interface: Send + Sync + 'static {
    type Protocol: Protocol;

    /// What a client with the connection `C` uses to call the commands.
    type Client<C: Connection>: From<C>;

    /// The number that replies carry to tell the interface.
    #[doc(alias = "InterfaceIdForDebug")]
    const ID: u32;

    /// Whether the interface comes from [`mitm_interface!`](crate::mitm_interface).
    #[doc(hidden)]
    const IS_MITM: bool;

    /// Runs the command of a request.
    #[doc(hidden)]
    fn dispatch(&self, call: &mut <Self::Protocol as Protocol>::Call<'_>) -> Result;
}

/// The versions of the system software that have a command, including both ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Versions {
    pub first: TargetFirmware,
    pub last: TargetFirmware,
}

impl Versions {
    pub const ALL: Self = Self {
        first: TargetFirmware::MIN,
        last: TargetFirmware::MAX,
    };

    /// A range that goes up to the newest known version also contains the updates after it.
    #[doc(alias = "MatchesVersion")]
    pub const fn contains(self, version: TargetFirmware) -> bool {
        let is_open = self.last.raw() == TargetFirmware::MAX.raw();
        self.first.raw() <= version.raw() && (is_open || version.raw() <= self.last.raw())
    }

    const fn overlaps(self, other: Self) -> bool {
        self.contains(other.first) || other.contains(self.first)
    }
}

/// An entry in the command table of an interface.
#[doc(hidden)]
#[doc(alias = "ServiceCommandMeta")]
pub struct Command<I: ?Sized, P: Protocol> {
    pub id: u32,
    pub versions: Versions,
    pub invoke: fn(&I, &mut P::Call<'_>) -> Result,
}

impl<I: ?Sized, P: Protocol> fmt::Debug for Command<I, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Command")
            .field("id", &self.id)
            .field("versions", &self.versions)
            .finish_non_exhaustive()
    }
}

impl<I: ?Sized, P: Protocol> Command<I, P> {
    /// Returns the first command with the ID that `version` has.
    pub(crate) fn find(commands: &[Self], id: u32, version: TargetFirmware) -> Option<&Self> {
        commands
            .iter()
            .find(|command| command.id == id && command.versions.contains(version))
    }
}

/// Refuses to send a command that the system does not have, because a server closes the session if
/// it gets one.
#[doc(hidden)]
#[inline]
pub fn check_version(versions: Versions) -> Result {
    if versions == Versions::ALL || versions.contains(ams_os::target_firmware()) {
        Ok(())
    } else {
        Err(sf::cmif::UNKNOWN_COMMAND_ID)
    }
}

/// Checks that no version has two commands with the same ID.
#[doc(hidden)]
pub const fn check_commands(commands: &[(u32, Versions)]) {
    let mut index = 0;
    while index < commands.len() {
        let (id, versions) = commands[index];
        assert!(
            versions.first.raw() <= versions.last.raw(),
            "a command ends before it starts"
        );
        let mut other = 0;
        while other < index {
            assert!(
                commands[other].0 != id || !versions.overlaps(commands[other].1),
                "two commands have the same ID"
            );
            other += 1;
        }
        index += 1;
    }
}

/// Defines an interface for CMIF.
///
/// It looks like a trait. Every method has the ID of its command in front, and the versions of the
/// system software that have it, if not all do. See the [crate documentation](crate) for an example
/// and for the types that methods can take and return.
///
/// ```text
/// ams_sf::interface! {
///     /// Documentation and attributes for the trait.
///     pub trait IName(debug ID) => ClientName {
///         [0] fn always(&self, value: u32) -> Result<u64>;
///         [1, V3_0_0..] fn since(&self);
///         [2, ..=V4_1_0] fn until(&self) -> Result;
///         [2, V5_0_0..=V8_1_1] fn between(&self) -> Result<(u32, bool)>;
///     }
/// }
/// ```
///
/// This defines
/// - the trait `IName`, which a server implements for its type. Methods take `&self`, because
///   several threads can serve the same object.
/// - [`Interface`] for `dyn IName`, which [`Object`](crate::Object) and the servers use.
/// - the structure `ClientName<C>` with the same methods, which send requests on a
///   [`Connection`]. If the running version does not have the command, they return
///   [`UNKNOWN_COMMAND_ID`](ams_results::sf::cmif::UNKNOWN_COMMAND_ID) and send nothing.
///
/// An interface with all commands of another one names it like a supertrait, as in
/// `trait IName(debug ID): IBase => ClientName`. The base must be in scope under that name. The
/// client gets the method `base` for its commands.
///
/// The debug ID is the one that upstream passes to `AMS_SF_DEFINE_INTERFACE`.
#[macro_export]
#[doc(alias = "AMS_SF_DEFINE_INTERFACE")]
#[doc(alias = "AMS_SF_DEFINE_INTERFACE_WITH_BASE")]
#[doc(alias = "AMS_SF_METHOD_INFO")]
macro_rules! interface {
    ($($tokens:tt)*) => {
        $crate::__interface! { cmif Cmif false $($tokens)* }
    };
}

/// Defines an interface for a server between a service and its clients, in the same form as
/// [`interface!`](crate::interface).
///
/// It only has the commands that the server changes. The others go to the real service, and so does
/// a command that returns
/// [`SHOULD_FORWARD_TO_SESSION`](ams_results::sm::mitm::SHOULD_FORWARD_TO_SESSION). Such a command
/// must not take handles, because they are gone after the first run.
///
/// Only sessions from [`ServerManager::register_mitm`](crate::ServerManager::register_mitm) can
/// forward requests.
#[macro_export]
#[doc(alias = "AMS_SF_DEFINE_MITM_INTERFACE")]
macro_rules! mitm_interface {
    ($($tokens:tt)*) => {
        $crate::__interface! { cmif Cmif true $($tokens)* }
    };
}

/// Defines an interface for TIPC, in the same form as [`interface!`](crate::interface).
///
/// Methods cannot take or return objects, and buffers are always mapped. The debug ID has no use,
/// so it is not there.
#[macro_export]
#[doc(alias = "AMS_TIPC_DEFINE_INTERFACE")]
#[doc(alias = "AMS_TIPC_METHOD_INFO")]
macro_rules! tipc_interface {
    (
        $(#[$meta:meta])*
        $visibility:vis trait $name:ident $(: $base:ident)? => $client:ident
        $body:tt
    ) => {
        $crate::__interface! {
            tipc Tipc false
            $(#[$meta])*
            $visibility trait $name(0) $(: $base)? => $client
            $body
        }
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! __versions {
    () => {
        $crate::Versions::ALL
    };
    ($first:ident ..) => {
        $crate::Versions {
            first: $crate::TargetFirmware::$first,
            last: $crate::TargetFirmware::MAX,
        }
    };
    (..= $last:ident) => {
        $crate::Versions {
            first: $crate::TargetFirmware::MIN,
            last: $crate::TargetFirmware::$last,
        }
    };
    ($first:ident ..= $last:ident) => {
        $crate::Versions {
            first: $crate::TargetFirmware::$first,
            last: $crate::TargetFirmware::$last,
        }
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! __method_result {
    () => {
        ()
    };
    ($result:ty) => {
        $result
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! __interface {
    (
        $module:ident $protocol:ident $is_mitm:literal
        $(#[$meta:meta])*
        $visibility:vis trait $name:ident($debug_id:literal) $(: $base:ident)? => $client:ident {
            $(
                $(#[$method_meta:meta])*
                [$id:expr $(, $($version:tt)+)?]
                fn $method:ident(&self $(, $argument:ident: $type:ty)* $(,)?) $(-> $result:ty)?;
            )*
        }
    ) => {
        $(#[$meta])*
        $visibility trait $name: $($base +)? Send + Sync + 'static {
            $(
                $(#[$method_meta])*
                #[allow(clippy::too_many_arguments, clippy::type_complexity)]
                fn $method(&self $(, $argument: $type)*) $(-> $result)?;
            )*
        }

        const _: () = $crate::__private::check_commands(&[
            $(($id, $crate::__versions!($($($version)+)?)),)*
        ]);

        impl $crate::Interface for dyn $name {
            type Protocol = $crate::$protocol;
            type Client<C: $crate::Connection> = $client<C>;

            const ID: u32 = $debug_id;
            const IS_MITM: bool = $is_mitm;

            fn dispatch(
                &self,
                call: &mut <$crate::$protocol as $crate::Protocol>::Call<'_>,
            ) -> $crate::Result {
                const COMMANDS: &[$crate::__private::Command<dyn $name, $crate::$protocol>] = &[$(
                    $crate::__private::Command {
                        id: $id,
                        versions: $crate::__versions!($($($version)+)?),
                        invoke: |object, call| {
                            const LAYOUT: &$crate::__private::Layout =
                                &$crate::__private::Layout::$module(
                                    &[$(<$type as $crate::Argument<'_>>::KIND),*],
                                    <<$crate::__method_result!($($result)?)
                                        as $crate::MethodResult>::Outputs
                                        as $crate::Outputs>::KINDS,
                                );
                            call.run(LAYOUT, |_arguments, _layout| {
                                let mut _index = 0..;
                                $(
                                    let $argument = <$type as $crate::Argument<'_>>::receive(
                                        _arguments,
                                        _layout.argument(_index.next().unwrap_or_default()),
                                    )?;
                                )*
                                Ok($crate::MethodResult::into_result(
                                    object.$method($($argument),*),
                                ))
                            })
                        },
                    },
                )*];
                match call.find(COMMANDS) {
                    Some(command) => (command.invoke)(self, call),
                    None => $crate::__dispatch_base!(self, call $(, $base)?),
                }
            }
        }

        impl<T: $name> $crate::__private::Implementer<T> for dyn $name {
            fn upcast(
                slot: &'static $crate::__private::Slot<T>,
            ) -> &'static $crate::__private::Slot<Self> {
                slot
            }
        }

        #[doc = concat!("Sends the commands of [`", stringify!($name), "`].")]
        #[derive(Clone, Copy, Debug)]
        $visibility struct $client<C>(C);

        impl<C: $crate::Connection> From<C> for $client<C> {
            fn from(connection: C) -> Self {
                Self(connection)
            }
        }

        #[allow(dead_code)]
        impl<C: $crate::Connection> $client<C> {
            /// Returns the connection that the requests use.
            $visibility const fn connection(&self) -> &C {
                &self.0
            }

            $(
                /// Returns a client for the commands of the base interface.
                $visibility fn base(&self) -> <dyn $base as $crate::Interface>::Client<&C> {
                    From::from(&self.0)
                }
            )?

            $(
                $(#[$method_meta])*
                #[allow(clippy::too_many_arguments, clippy::type_complexity)]
                $visibility fn $method(
                    &self
                    $(, $argument: <$type as $crate::ClientArgument>::Value<'_>)*
                ) -> $crate::Result<
                    <<$crate::__method_result!($($result)?)
                        as $crate::MethodResult>::Outputs
                        as $crate::Outputs>::Client<C>,
                > {
                    const LAYOUT: &$crate::__private::Layout =
                        &$crate::__private::Layout::$module(
                            &[$(<$type as $crate::Argument<'_>>::KIND),*],
                            <<$crate::__method_result!($($result)?)
                                as $crate::MethodResult>::Outputs
                                as $crate::Outputs>::KINDS,
                        );
                    $crate::__private::check_version($crate::__versions!($($($version)+)?))?;
                    let mut _request = $crate::__private::Parameters::new();
                    let mut _index = 0..;
                    $(
                        <$type as $crate::ClientArgument>::send(
                            $argument,
                            &mut _request,
                            LAYOUT.argument(_index.next().unwrap_or_default()),
                        );
                    )*
                    let mut response = $crate::__private::Response::new();
                    $crate::$module::send(&self.0, $id, LAYOUT, &_request, &mut response)?;
                    Ok(<<$crate::__method_result!($($result)?)
                        as $crate::MethodResult>::Outputs
                        as $crate::Outputs>::receive::<C>(
                            &mut response,
                            |index| LAYOUT.output(index),
                        ))
                }
            )*
        }
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! __dispatch_base {
    ($self:ident, $call:ident) => {
        Err($call.unknown_command())
    };
    ($self:ident, $call:ident, $base:ident) => {
        <dyn $base as $crate::Interface>::dispatch($self as &dyn $base, $call)
    };
}
