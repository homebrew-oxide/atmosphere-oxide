// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::transport::{Disconnected, Listener, Stream, Transport};

/// One of two kinds of connections, for programs that choose while they run.
#[derive(Clone, Copy, Debug)]
pub enum Either<A, B> {
    First(A),
    Second(B),
}

impl<A: Transport, B: Transport> Transport for Either<A, B> {
    type Listener = Either<A::Listener, B::Listener>;
    type Stream = Either<A::Stream, B::Stream>;

    fn bind(&self) -> Result<Self::Listener, Disconnected> {
        match self {
            Self::First(transport) => transport.bind().map(Either::First),
            Self::Second(transport) => transport.bind().map(Either::Second),
        }
    }
}

impl<A: Listener, B: Listener> Listener for Either<A, B> {
    type Stream = Either<A::Stream, B::Stream>;

    fn listen(&self) -> Result<(), Disconnected> {
        match self {
            Self::First(listener) => listener.listen(),
            Self::Second(listener) => listener.listen(),
        }
    }

    fn accept(&self) -> Result<Self::Stream, Disconnected> {
        match self {
            Self::First(listener) => listener.accept().map(Either::First),
            Self::Second(listener) => listener.accept().map(Either::Second),
        }
    }
}

impl<A: Stream, B: Stream> Stream for Either<A, B> {
    fn receive(&self, data: &mut [u8]) -> Result<usize, Disconnected> {
        match self {
            Self::First(stream) => stream.receive(data),
            Self::Second(stream) => stream.receive(data),
        }
    }

    fn send(&self, data: &[u8]) -> Result<(), Disconnected> {
        match self {
            Self::First(stream) => stream.send(data),
            Self::Second(stream) => stream.send(data),
        }
    }

    fn shut_down(&self) {
        match self {
            Self::First(stream) => stream.shut_down(),
            Self::Second(stream) => stream.shut_down(),
        }
    }
}
