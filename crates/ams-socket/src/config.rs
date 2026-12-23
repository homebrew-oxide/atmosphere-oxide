// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The configuration of the service for one program.

use ams_os::MEMORY_PAGE_SIZE;
use ams_results::{Result, socket};
use ams_util::KIB;

/// The most calls that can wait for the service at the same time.
#[doc(alias = "ConcurrencyLimitMax")]
pub const MAX_CONCURRENCY: usize = 14;

/// The version of the messages to the service.
#[doc(alias = "LibraryVersion")]
pub const LIBRARY_VERSION: u32 = 7;

#[doc(alias = "MemoryPoolAlignment")]
pub const MEMORY_ALIGNMENT: usize = 4 * KIB;

#[doc(alias = "DefaultTcpAutoBufferSizeMax")]
const DEFAULT_TCP_BUFFER_SIZE_MAX: usize = 192 * KIB;

/// The least memory for programs that are not part of the system.
#[doc(alias = "MinTransferMemorySize")]
pub const MIN_MEMORY_SIZE: usize = 2 * DEFAULT_TCP_BUFFER_SIZE_MAX + 128 * KIB;

/// The least memory for programs of the system.
#[doc(alias = "MinMemHeapAllocatorSize")]
pub const MIN_SYSTEM_MEMORY_SIZE: usize = 16 * KIB;

/// The size of the packets that the service rounds buffers up to.
const PACKET_SIZE: usize = 1500;

/// The sizes of buffers in the service, in bytes, and other limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub version: u32,
    /// Uses `bsd:s` instead of `bsd:u`.
    pub is_system: bool,
    pub tcp_initial_send_size: u32,
    pub tcp_initial_receive_size: u32,
    /// How far the buffer can grow, or zero if it cannot.
    pub tcp_max_send_size: u32,
    /// How far the buffer can grow, or zero if it cannot.
    pub tcp_max_receive_size: u32,
    pub udp_send_size: u32,
    pub udp_receive_size: u32,
    /// The size of all buffers relative to their data, from 1 to 8.
    #[doc(alias = "SetSocketBufferEfficiency")]
    pub efficiency: u32,
    /// How many calls can wait for the service at the same time, up to [`MAX_CONCURRENCY`].
    #[doc(alias = "SetConcurrencyCountMax")]
    pub concurrency: usize,
}

impl Config {
    /// For programs of the system.
    #[doc(alias = "SystemConfigDefault")]
    pub const SYSTEM: Self = Self {
        version: LIBRARY_VERSION,
        is_system: true,
        tcp_initial_send_size: 32 * KIB as u32,
        tcp_initial_receive_size: 64 * KIB as u32,
        tcp_max_send_size: 256 * KIB as u32,
        tcp_max_receive_size: 256 * KIB as u32,
        udp_send_size: 9 * KIB as u32,
        udp_receive_size: 42240,
        efficiency: 2,
        concurrency: 8,
    };

    /// For programs of the system with little memory.
    #[doc(alias = "SystemConfigLightDefault")]
    pub const SYSTEM_LIGHT: Self = Self {
        tcp_initial_send_size: 16 * KIB as u32,
        tcp_initial_receive_size: 16 * KIB as u32,
        tcp_max_send_size: 0,
        tcp_max_receive_size: 0,
        concurrency: 2,
        ..Self::SYSTEM
    };

    /// Returns the most memory that a TCP socket uses in the service.
    #[doc(alias = "PerTcpSocketWorstCaseMemoryPoolSize")]
    pub const fn tcp_socket_memory_size(&self) -> usize {
        const fn largest(initial: u32, max: u32) -> u32 {
            if initial > max { initial } else { max }
        }
        self.memory_size(
            largest(self.tcp_initial_send_size, self.tcp_max_send_size),
            largest(self.tcp_initial_receive_size, self.tcp_max_receive_size),
        )
    }

    /// Returns the most memory that a UDP socket uses in the service.
    #[doc(alias = "PerUdpSocketWorstCaseMemoryPoolSize")]
    pub const fn udp_socket_memory_size(&self) -> usize {
        self.memory_size(self.udp_send_size, self.udp_receive_size)
    }

    const fn memory_size(&self, send: u32, receive: u32) -> usize {
        let packets =
            (send as usize).div_ceil(PACKET_SIZE) + (receive as usize).div_ceil(PACKET_SIZE);
        (packets * PACKET_SIZE * self.efficiency as usize).next_multiple_of(MEMORY_PAGE_SIZE)
    }

    pub(crate) fn check(&self, memory: &[u8]) -> Result {
        assert!(
            (1..=MAX_CONCURRENCY).contains(&self.concurrency),
            "the concurrency is out of range"
        );
        assert!(
            (1..=8).contains(&self.efficiency),
            "the efficiency is out of range"
        );
        let min_size = match self.is_system {
            true => MIN_SYSTEM_MEMORY_SIZE,
            false => MIN_MEMORY_SIZE,
        };
        match memory.len() >= min_size {
            true => Ok(()),
            false => Err(socket::INSUFFICIENT_PROVIDED_MEMORY),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sockets_need_as_much_memory_as_upstream_says() {
        assert_eq!(Config::SYSTEM.tcp_socket_memory_size(), 0x10_1000);
        assert_eq!(Config::SYSTEM.udp_socket_memory_size(), 0x1_B000);
        assert_eq!(Config::SYSTEM_LIGHT.tcp_socket_memory_size(), 0x1_1000);
        assert_eq!(Config::SYSTEM_LIGHT.udp_socket_memory_size(), 0x1_B000);
    }
}
