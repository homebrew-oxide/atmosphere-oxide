// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::Result;
use ams_results::htclow::HTCCTRL_STATE_TRANSITION_NOT_ALLOWED;

use crate::types::{ChannelKey, ModuleId};

/// The state of the connection to the computer.
#[doc(alias = "HtcctrlState")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    DriverConnected = 0,
    SentConnectFromHost = 1,
    Connected = 2,
    SentReadyFromHost = 3,
    Ready = 4,
    SentSuspendFromTarget = 5,
    EnterSleep = 6,
    Sleep = 7,
    ExitSleep = 8,
    SentResumeFromTarget = 9,
    Disconnected = 10,
    DriverDisconnected = 11,
    Error = 12,
}

impl State {
    #[doc(alias = "IsStateTransitionAllowed")]
    pub const fn can_become(self, next: Self) -> bool {
        // Only a connection that sleeps may survive without the driver.
        let is_end = matches!(
            next,
            Self::Disconnected | Self::DriverDisconnected | Self::Error
        );
        match self {
            Self::DriverConnected => is_end || matches!(next, Self::SentConnectFromHost),
            Self::SentConnectFromHost => is_end || matches!(next, Self::Connected),
            Self::Connected => is_end || matches!(next, Self::SentReadyFromHost),
            Self::SentReadyFromHost => is_end || matches!(next, Self::Ready),
            Self::Ready => is_end || matches!(next, Self::SentSuspendFromTarget),
            Self::SentSuspendFromTarget => is_end || matches!(next, Self::EnterSleep),
            Self::EnterSleep => is_end || matches!(next, Self::Sleep),
            Self::Sleep => matches!(next, Self::ExitSleep),
            Self::ExitSleep => is_end || matches!(next, Self::SentResumeFromTarget),
            Self::SentResumeFromTarget => is_end || matches!(next, Self::Ready),
            Self::Disconnected => is_end || matches!(next, Self::SentConnectFromHost),
            Self::DriverDisconnected => matches!(next, Self::DriverConnected),
            Self::Error => is_end,
        }
    }

    pub const fn is_disconnected(self) -> bool {
        matches!(self, Self::Disconnected | Self::DriverDisconnected)
    }

    pub const fn is_connected(self) -> bool {
        matches!(self, Self::Connected | Self::SentReadyFromHost) || self.is_readied()
    }

    pub const fn is_readied(self) -> bool {
        matches!(self, Self::Ready) || self.is_sleeping()
    }

    pub const fn is_sleeping(self) -> bool {
        matches!(
            self,
            Self::SentSuspendFromTarget
                | Self::EnterSleep
                | Self::Sleep
                | Self::ExitSleep
                | Self::SentResumeFromTarget
        )
    }
}

/// Whether the computer supports a service channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Support {
    #[default]
    Unknown,
    Supported,
    Unsupported,
}

/// Whether the console has connected a service channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Progress {
    #[default]
    NotConnecting,
    Connecting,
    /// All service channels were connecting, and the computer knows it.
    Checked,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ServiceChannel {
    support: Support,
    #[doc(alias = "connect")]
    progress: Progress,
}

/// The channels that must connect before the connection is ready.
#[doc(alias = "ServiceChannels")]
pub(crate) const SERVICE_CHANNELS: [ChannelKey; 4] = [
    ChannelKey::new(ModuleId::HTCFS, 0),
    ChannelKey::new(ModuleId::HTCMISC, 1),
    ChannelKey::new(ModuleId::HTCMISC, 2),
    ChannelKey::new(ModuleId::HTCS, 0),
];

#[doc(alias = "HtcctrlStateMachine")]
#[derive(Debug)]
pub(crate) struct StateMachine {
    state: State,
    previous: State,
    /// In the order of [`SERVICE_CHANNELS`].
    services: [ServiceChannel; SERVICE_CHANNELS.len()],
}

impl StateMachine {
    pub const fn new() -> Self {
        Self {
            state: State::DriverDisconnected,
            previous: State::DriverDisconnected,
            services: [ServiceChannel {
                support: Support::Unknown,
                progress: Progress::NotConnecting,
            }; SERVICE_CHANNELS.len()],
        }
    }

    pub const fn state(&self) -> State {
        self.state
    }

    /// Changes the state and returns whether it is a different one.
    #[doc(alias = "SetHtcctrlState")]
    pub fn set_state(&mut self, next: State) -> Result<bool> {
        if !self.state.can_become(next) {
            return Err(HTCCTRL_STATE_TRANSITION_NOT_ALLOWED);
        }
        if self.state == next {
            return Ok(false);
        }
        if next.is_disconnected() {
            self.services = Default::default();
        }
        self.previous = self.state;
        self.state = next;
        Ok(true)
    }

    fn service(&self, channel: ChannelKey) -> Option<&ServiceChannel> {
        let index = SERVICE_CHANNELS.iter().position(|key| *key == channel)?;
        Some(&self.services[index])
    }

    fn service_mut(&mut self, channel: ChannelKey) -> Option<&mut ServiceChannel> {
        let index = SERVICE_CHANNELS.iter().position(|key| *key == channel)?;
        Some(&mut self.services[index])
    }

    #[doc(alias = "IsConnectedStatusChanged")]
    pub const fn has_connected_changed(&self) -> bool {
        self.previous.is_connected() != self.state.is_connected()
    }

    #[doc(alias = "IsSleepingStatusChanged")]
    pub const fn has_sleeping_changed(&self) -> bool {
        self.previous.is_sleeping() != self.state.is_sleeping()
    }

    /// Returns whether the computer wants to know about changes of the power state.
    #[doc(alias = "IsInformationNeeded")]
    pub const fn needs_information(&self) -> bool {
        !self.state.is_disconnected() && !matches!(self.state, State::DriverConnected)
    }

    #[doc(alias = "IsDisconnectionNeeded")]
    pub const fn needs_disconnection(&self) -> bool {
        !self.state.is_disconnected()
            && !matches!(self.state, State::Sleep | State::DriverConnected)
    }

    /// Returns whether the computer waits for the answer to its ready packet, and all service
    /// channels are waiting for the connection.
    #[doc(alias = "IsPossibleToSendReady")]
    pub fn can_send_ready(&self) -> bool {
        self.state == State::SentReadyFromHost
            && self
                .services
                .iter()
                .all(|service| service.progress == Progress::Connecting)
    }

    #[doc(alias = "IsUnsupportedServiceChannelToShutdown")]
    pub fn must_shut_down(&self, channel: ChannelKey) -> bool {
        self.service(channel).is_some_and(|service| {
            service.progress == Progress::Checked && service.support == Support::Unsupported
        })
    }

    #[doc(alias = "IsConnectable")]
    pub fn is_connectable(&self, channel: ChannelKey) -> bool {
        self.state.is_connected()
            && self
                .service(channel)
                .is_none_or(|service| service.progress != Progress::Checked)
    }

    fn set_progress(&mut self, channel: ChannelKey, progress: Progress) {
        if let Some(service) = self.service_mut(channel)
            && service.progress != Progress::Checked
        {
            service.progress = progress;
        }
    }

    pub fn set_connecting(&mut self, channel: ChannelKey) {
        self.set_progress(channel, Progress::Connecting);
    }

    pub fn set_not_connecting(&mut self, channel: ChannelKey) {
        self.set_progress(channel, Progress::NotConnecting);
    }

    #[doc(alias = "SetConnectingChecked")]
    pub fn set_checked(&mut self) {
        for service in &mut self.services {
            service.progress = Progress::Checked;
        }
    }

    /// Stores which service channels are in the list from the computer.
    #[doc(alias = "NotifySupportedServiceChannels")]
    pub fn set_supported(&mut self, supported: impl Iterator<Item = ChannelKey> + Clone) {
        for (key, service) in SERVICE_CHANNELS.iter().zip(&mut self.services) {
            let is_supported = supported
                .clone()
                .any(|other| (other.module, other.channel) == (key.module, key.channel));
            service.support = if is_supported {
                Support::Supported
            } else {
                Support::Unsupported
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use State::*;

    const STATES: [State; 13] = [
        DriverConnected,
        SentConnectFromHost,
        Connected,
        SentReadyFromHost,
        Ready,
        SentSuspendFromTarget,
        EnterSleep,
        Sleep,
        ExitSleep,
        SentResumeFromTarget,
        Disconnected,
        DriverDisconnected,
        Error,
    ];

    /// One row for every state, and in it one digit for every next state, in order.
    const TRANSITIONS: [&str; 13] = [
        "0100000000111", // DriverConnected
        "0010000000111", // SentConnectFromHost
        "0001000000111", // Connected
        "0000100000111", // SentReadyFromHost
        "0000010000111", // Ready
        "0000001000111", // SentSuspendFromTarget
        "0000000100111", // EnterSleep
        "0000000010000", // Sleep
        "0000000001111", // ExitSleep
        "0000100000111", // SentResumeFromTarget
        "0100000000111", // Disconnected
        "1000000000000", // DriverDisconnected
        "0000000000111", // Error
    ];

    /// Disconnected, connected, readied and sleeping.
    const CLASSES: [&str; 13] = [
        "0000", // DriverConnected
        "0000", // SentConnectFromHost
        "0100", // Connected
        "0100", // SentReadyFromHost
        "0110", // Ready
        "0111", // SentSuspendFromTarget
        "0111", // EnterSleep
        "0111", // Sleep
        "0111", // ExitSleep
        "0111", // SentResumeFromTarget
        "1000", // Disconnected
        "1000", // DriverDisconnected
        "0000", // Error
    ];

    fn machine_in(state: State) -> StateMachine {
        StateMachine {
            state,
            ..StateMachine::new()
        }
    }

    #[test]
    fn transitions() {
        for (from, row) in STATES.into_iter().zip(TRANSITIONS) {
            for (to, allowed) in STATES.into_iter().zip(row.bytes()) {
                let mut machine = machine_in(from);
                let result = machine.set_state(to);
                if allowed == b'1' {
                    assert_eq!(result, Ok(from != to), "{from:?} to {to:?}");
                    assert_eq!(machine.state(), to);
                } else {
                    assert_eq!(
                        result,
                        Err(HTCCTRL_STATE_TRANSITION_NOT_ALLOWED),
                        "{from:?} to {to:?}"
                    );
                    assert_eq!(machine.state(), from);
                }
            }
        }
    }

    #[test]
    fn classes() {
        for (state, row) in STATES.into_iter().zip(CLASSES) {
            let classes = [
                state.is_disconnected(),
                state.is_connected(),
                state.is_readied(),
                state.is_sleeping(),
            ];
            assert_eq!(classes.map(u8::from).map(|c| c + b'0'), row.as_bytes());

            let machine = machine_in(state);
            let is_gone = matches!(state, Disconnected | DriverDisconnected);
            assert_eq!(
                machine.needs_information(),
                !is_gone && state != DriverConnected
            );
            assert_eq!(
                machine.needs_disconnection(),
                !is_gone && state != DriverConnected && state != Sleep
            );
        }
    }

    #[test]
    fn reports_changes_since_the_last_state() {
        let mut machine = machine_in(SentConnectFromHost);
        machine.set_state(Connected).unwrap();
        assert!(machine.has_connected_changed());
        assert!(!machine.has_sleeping_changed());
        machine.set_state(SentReadyFromHost).unwrap();
        assert!(!machine.has_connected_changed());
        machine.set_state(Ready).unwrap();
        machine.set_state(SentSuspendFromTarget).unwrap();
        assert!(machine.has_sleeping_changed());
        machine.set_state(DriverDisconnected).unwrap();
        assert!(machine.has_connected_changed());
        assert!(machine.has_sleeping_changed());
    }

    #[test]
    fn is_ready_when_all_services_connect() {
        let mut machine = machine_in(SentReadyFromHost);
        for (index, channel) in SERVICE_CHANNELS.into_iter().enumerate() {
            assert!(!machine.can_send_ready(), "{index}");
            assert!(machine.is_connectable(channel));
            machine.set_connecting(channel);
        }
        assert!(machine.can_send_ready());
        machine.set_not_connecting(SERVICE_CHANNELS[1]);
        assert!(!machine.can_send_ready());
        machine.set_connecting(SERVICE_CHANNELS[1]);

        machine.state = Connected;
        assert!(!machine.can_send_ready());
        machine.state = SentReadyFromHost;

        machine.set_checked();
        assert!(!machine.can_send_ready());
        // This is final until the connection ends.
        machine.set_not_connecting(SERVICE_CHANNELS[0]);
        assert!(!machine.is_connectable(SERVICE_CHANNELS[0]));
        assert!(machine.is_connectable(ChannelKey::new(ModuleId::HTCS, 0x48)));

        machine.set_state(Disconnected).unwrap();
        assert_eq!(machine.services, [ServiceChannel::default(); 4]);
        assert!(!machine.is_connectable(ChannelKey::new(ModuleId::HTCS, 0x48)));
    }

    #[test]
    fn shuts_down_what_the_computer_does_not_support() {
        let mut machine = machine_in(SentReadyFromHost);
        let ignored_part = ChannelKey {
            reserved: 7,
            ..SERVICE_CHANNELS[2]
        };
        machine.set_supported([SERVICE_CHANNELS[0], ignored_part].into_iter());
        assert!(!machine.must_shut_down(SERVICE_CHANNELS[1]));
        machine.set_checked();
        let results = SERVICE_CHANNELS.map(|channel| machine.must_shut_down(channel));
        assert_eq!(results, [false, true, false, true]);
        assert!(!machine.must_shut_down(ChannelKey::new(ModuleId::HTCS, 5)));
    }
}
