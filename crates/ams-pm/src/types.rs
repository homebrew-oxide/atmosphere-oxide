// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::open_enums;
use ams_os::target_firmware;
use ams_sf::{TargetFirmware, values};
use bytemuck::{Pod, Zeroable};

open_enums! {
    pub struct BootMode(u32) {
        NORMAL = 0,
        MAINTENANCE = 1,
        SAFE_MODE = 2,
    }

    /// Processes that share memory, threads and other resources.
    pub struct ResourceLimitGroup(u32) {
        #[doc(alias = "ResourceLimitGroup_System")]
        SYSTEM = 0,
        #[doc(alias = "ResourceLimitGroup_Application")]
        APPLICATION = 1,
        #[doc(alias = "ResourceLimitGroup_Applet")]
        APPLET = 2,
    }

    /// What happened to a process.
    pub struct ProcessEvent(u32) {
        NONE = 0,
        EXITED = 1,
        STARTED = 2,
        EXCEPTION = 3,
        DEBUG_RUNNING = 4,
        DEBUG_BREAK = 5,
    }

    /// The numbers of [`ProcessEvent`] before 5.0.0.
    pub struct ProcessEventDeprecated(u32) {
        NONE = 0,
        EXCEPTION = 1,
        EXITED = 2,
        DEBUG_RUNNING = 3,
        DEBUG_BREAK = 4,
        STARTED = 5,
    }
}

impl ResourceLimitGroup {
    #[doc(alias = "ResourceLimitGroup_Count")]
    pub const COUNT: usize = 3;
}

/// Both sets of numbers. Only the names are in the same order.
const EVENTS: [(ProcessEvent, ProcessEventDeprecated); 6] = [
    (ProcessEvent::NONE, ProcessEventDeprecated::NONE),
    (ProcessEvent::EXITED, ProcessEventDeprecated::EXITED),
    (ProcessEvent::STARTED, ProcessEventDeprecated::STARTED),
    (ProcessEvent::EXCEPTION, ProcessEventDeprecated::EXCEPTION),
    (
        ProcessEvent::DEBUG_RUNNING,
        ProcessEventDeprecated::DEBUG_RUNNING,
    ),
    (
        ProcessEvent::DEBUG_BREAK,
        ProcessEventDeprecated::DEBUG_BREAK,
    ),
];

impl ProcessEvent {
    /// Returns the number of the event in messages of this version of the system.
    ///
    /// # Panics
    ///
    /// Panics if the event has no name, but only before 5.0.0.
    #[doc(alias = "GetProcessEventValue")]
    pub fn value(self) -> u32 {
        if target_firmware() >= TargetFirmware::V5_0_0 {
            return self.0;
        }
        let deprecated = EVENTS.iter().find(|(event, _)| *event == self);
        deprecated.expect("an event with a name").1.0
    }
}

bitflags::bitflags! {
    /// How to start a program.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct LaunchFlags: u32 {
        #[doc(alias = "LaunchFlags_SignalOnExit")]
        const SIGNAL_ON_EXIT = 1 << 0;
        #[doc(alias = "LaunchFlags_SignalOnStart")]
        const SIGNAL_ON_START = 1 << 1;
        #[doc(alias = "LaunchFlags_SignalOnException")]
        const SIGNAL_ON_EXCEPTION = 1 << 2;
        #[doc(alias = "LaunchFlags_SignalOnDebugEvent")]
        const SIGNAL_ON_DEBUG_EVENT = 1 << 3;
        #[doc(alias = "LaunchFlags_StartSuspended")]
        const START_SUSPENDED = 1 << 4;
        #[doc(alias = "LaunchFlags_DisableAslr")]
        const DISABLE_ASLR = 1 << 5;
    }

    /// The bits of [`LaunchFlags`] before 5.0.0.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct LaunchFlagsDeprecated: u32 {
        #[doc(alias = "LaunchFlagsDeprecated_SignalOnExit")]
        const SIGNAL_ON_EXIT = 1 << 0;
        #[doc(alias = "LaunchFlagsDeprecated_StartSuspended")]
        const START_SUSPENDED = 1 << 1;
        #[doc(alias = "LaunchFlagsDeprecated_SignalOnException")]
        const SIGNAL_ON_EXCEPTION = 1 << 2;
        #[doc(alias = "LaunchFlagsDeprecated_DisableAslr")]
        const DISABLE_ASLR = 1 << 3;
        #[doc(alias = "LaunchFlagsDeprecated_SignalOnDebugEvent")]
        const SIGNAL_ON_DEBUG_EVENT = 1 << 4;
        #[doc(alias = "LaunchFlagsDeprecated_SignalOnStart")]
        const SIGNAL_ON_START = 1 << 5;
    }
}

const FLAGS: [(LaunchFlags, LaunchFlagsDeprecated); 6] = [
    (
        LaunchFlags::SIGNAL_ON_EXIT,
        LaunchFlagsDeprecated::SIGNAL_ON_EXIT,
    ),
    (
        LaunchFlags::SIGNAL_ON_START,
        LaunchFlagsDeprecated::SIGNAL_ON_START,
    ),
    (
        LaunchFlags::SIGNAL_ON_EXCEPTION,
        LaunchFlagsDeprecated::SIGNAL_ON_EXCEPTION,
    ),
    (
        LaunchFlags::SIGNAL_ON_DEBUG_EVENT,
        LaunchFlagsDeprecated::SIGNAL_ON_DEBUG_EVENT,
    ),
    (
        LaunchFlags::START_SUSPENDED,
        LaunchFlagsDeprecated::START_SUSPENDED,
    ),
    (
        LaunchFlags::DISABLE_ASLR,
        LaunchFlagsDeprecated::DISABLE_ASLR,
    ),
];

impl LaunchFlags {
    /// Returns the bits in messages of this version of the system.
    pub fn value(self) -> u32 {
        if target_firmware() >= TargetFirmware::V5_0_0 {
            return self.bits();
        }
        FLAGS
            .iter()
            .filter(|(flag, _)| self.contains(*flag))
            .fold(0, |bits, (_, deprecated)| bits | deprecated.bits())
    }

    /// Takes the bits from a message of this version of the system. Unknown bits get lost.
    #[doc(alias = "LaunchFlagsMask")]
    pub fn from_value(value: u32) -> Self {
        if target_firmware() >= TargetFirmware::V5_0_0 {
            return Self::from_bits_truncate(value);
        }
        FLAGS
            .iter()
            .filter(|(_, deprecated)| value & deprecated.bits() != 0)
            .fold(Self::empty(), |flags, (flag, _)| flags | *flag)
    }
}

/// How much of a resource limit applets use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ResourceLimitValue {
    pub physical_memory: u64,
    pub thread_count: u32,
    pub event_count: u32,
    pub transfer_memory_count: u32,
    pub session_count: u32,
}

/// An event and the process that it is about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ProcessEventInfo {
    /// The number depends on the version of the system. See [`Self::process_event`].
    pub event: u32,
    reserved: u32,
    pub process_id: u64,
}

impl ProcessEventInfo {
    pub fn new(event: ProcessEvent, process_id: u64) -> Self {
        Self {
            event: event.value(),
            reserved: 0,
            process_id,
        }
    }

    /// Returns `None` for a number without a name, but only before 5.0.0.
    #[doc(alias = "GetProcessEvent")]
    pub fn process_event(&self) -> Option<ProcessEvent> {
        if target_firmware() >= TargetFirmware::V5_0_0 {
            return Some(ProcessEvent(self.event));
        }
        let event = EVENTS
            .iter()
            .find(|(_, deprecated)| deprecated.0 == self.event);
        event.map(|(event, _)| *event)
    }
}

const _: () = {
    assert!(size_of::<ResourceLimitValue>() == 0x18);
    assert!(size_of::<ProcessEventInfo>() == 0x10);
};

values!(ResourceLimitValue, ProcessEventInfo);

#[cfg(test)]
mod tests {
    use ams_os::set_target_firmware;

    use super::*;

    /// One test for all versions, because they are the same for all threads.
    #[test]
    fn numbers_depend_on_the_version() {
        let flags = LaunchFlags::SIGNAL_ON_EXIT | LaunchFlags::START_SUSPENDED;

        set_target_firmware(TargetFirmware::V5_0_0);
        let info = ProcessEventInfo::new(ProcessEvent::EXITED, 7);
        assert_eq!((info.event, info.process_id), (1, 7));
        assert_eq!(info.process_event(), Some(ProcessEvent::EXITED));
        assert_eq!(flags.value(), 0x11);
        assert_eq!(LaunchFlags::from_value(0xFFFF_FFD1), flags);

        set_target_firmware(TargetFirmware::V4_1_0);
        assert_eq!(info.process_event(), Some(ProcessEvent::EXCEPTION));
        let events = [0, 1, 2, 3, 4, 5].map(|event| ProcessEvent(event).value());
        assert_eq!(events, [0, 2, 5, 1, 3, 4]);
        for event in 0..6 {
            let info = ProcessEventInfo::new(ProcessEvent(event), 0);
            assert_eq!(info.process_event(), Some(ProcessEvent(event)));
        }
        let unknown = ProcessEventInfo {
            event: 6,
            ..ProcessEventInfo::default()
        };
        assert_eq!(unknown.process_event(), None);
        assert_eq!(flags.value(), 0x3);
        assert_eq!(LaunchFlags::from_value(0xFFFF_FFC3), flags);
        for bit in 0..6 {
            let flag = LaunchFlags::from_bits_retain(1 << bit);
            assert_eq!(LaunchFlags::from_value(flag.value()), flag);
        }
    }
}
