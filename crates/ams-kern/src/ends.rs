// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Objects with an end for a server and one for its clients.
//!
//! Processes have handles for an end and not for the whole object. Each end is an
//! object of its own, so the other one notices when nobody uses it anymore. An
//! end keeps the object that both belong to.

use ams_kern_base::slab::{KRef, Kind, Object, Slab};

/// What the two ends share.
pub trait TwoEnded: Object {
    const SERVER_KIND: Kind;
    const CLIENT_KIND: Kind;

    fn server_slab() -> &'static Slab<ServerEnd<Self>>;
    fn client_slab() -> &'static Slab<ClientEnd<Self>>;

    /// Nobody uses the end for the server anymore. This can block.
    #[doc(alias = "OnServerClosed")]
    fn close_server(&self);

    /// The same for the other end.
    #[doc(alias = "OnClientClosed")]
    fn close_client(&self);
}

macro_rules! ends {
    ($($(#[$meta:meta])* $name:ident: $slab:ident, $kind:ident, $close:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Debug)]
        pub struct $name<T: TwoEnded>(Option<KRef<T>>);

        impl<T: TwoEnded> Object for $name<T> {
            const KIND: Kind = T::$kind;
            const EMPTY: Self = Self(None);
            type Leftover = Option<KRef<T>>;

            fn slab() -> &'static Slab<Self> {
                T::$slab()
            }

            fn destroy(&mut self) -> Self::Leftover {
                let parent = self.0.take();
                if let Some(parent) = &parent {
                    parent.$close();
                }
                parent
            }
        }

        impl<T: TwoEnded> $name<T> {
            fn new(parent: &KRef<T>) -> KRef<Self> {
                let mut end = Self::slab()
                    .allocate()
                    .expect("there are as many ends as objects");
                end.0 = Some(parent.clone());
                end.share()
            }

            #[doc(alias = "GetParent")]
            pub fn parent(&self) -> &KRef<T> {
                self.0.as_ref().expect("the end is not set up")
            }
        }
    )+};
}

ends! {
    /// The end that receives.
    ServerEnd: server_slab, SERVER_KIND, close_server;
    /// The end that connects or sends.
    ClientEnd: client_slab, CLIENT_KIND, close_client;
}

/// Creates the ends of a new object.
///
/// The slot of an end is free again before the one of its object. So this never
/// fails if the three slabs have the same size.
pub(crate) fn create<T: TwoEnded>(parent: &KRef<T>) -> (KRef<ServerEnd<T>>, KRef<ClientEnd<T>>) {
    (ServerEnd::new(parent), ClientEnd::new(parent))
}
