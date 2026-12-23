// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::Result;
use ams_results::htclow::OUT_OF_TASK;

use crate::signals::Signals;
use crate::types::ChannelKey;

/// How many threads can wait at a time.
#[doc(alias = "MaxTaskCount")]
pub(crate) const MAX_TASKS: usize = 0x80;

/// What a thread waits for.
#[doc(alias = "TaskType")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskKind {
    /// At least this much data in the receive buffer.
    Receive(usize),
    /// Room in the send buffer.
    Send,
    /// An empty send buffer.
    Flush,
    /// The end of the handshake between both sides.
    Connect,
}

/// Why a task has ended.
#[doc(alias = "EventTrigger")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trigger {
    Disconnect,
    ReceiveData,
    SendComplete,
    SendReady,
    SendBufferEmpty,
    ConnectReady,
}

#[derive(Clone, Copy, Debug)]
struct Task {
    channel: ChannelKey,
    kind: TaskKind,
    trigger: Option<Trigger>,
}

/// A running task. The thread that has it waits for its event and then ends it.
#[must_use]
#[derive(Debug)]
pub(crate) struct TaskId(usize);

impl TaskId {
    pub fn wait(&self, signals: &Signals) {
        signals.tasks[self.0].wait();
    }

    pub fn index(&self) -> usize {
        self.0
    }
}

#[doc(alias = "TaskManager")]
#[derive(Debug)]
pub(crate) struct Tasks([Option<Task>; MAX_TASKS]);

impl Tasks {
    pub const fn new() -> Self {
        Self([None; MAX_TASKS])
    }

    #[doc(alias = "AllocateTask")]
    pub fn begin(
        &mut self,
        signals: &Signals,
        channel: ChannelKey,
        kind: TaskKind,
    ) -> Result<TaskId> {
        let index = self.0.iter().position(Option::is_none).ok_or(OUT_OF_TASK)?;
        self.0[index] = Some(Task {
            channel,
            kind,
            trigger: None,
        });
        signals.tasks[index].clear();
        Ok(TaskId(index))
    }

    /// Frees a task and returns why it has ended.
    #[doc(alias = "FreeTask")]
    #[doc(alias = "GetTrigger")]
    pub fn finish(&mut self, id: TaskId) -> Option<Trigger> {
        self.0[id.0].take()?.trigger
    }

    /// Ends a task, if nothing else did before.
    #[doc(alias = "CompleteTask")]
    pub fn complete(&mut self, signals: &Signals, id: &TaskId, trigger: Trigger) {
        self.complete_at(signals, id.0, trigger);
    }

    fn complete_at(&mut self, signals: &Signals, index: usize, trigger: Trigger) {
        if let Some(task) = &mut self.0[index]
            && task.trigger.is_none()
        {
            task.trigger = Some(trigger);
            signals.tasks[index].signal();
        }
    }

    fn complete_all(
        &mut self,
        signals: &Signals,
        trigger: Trigger,
        ends: impl Fn(ChannelKey, TaskKind) -> bool,
    ) {
        for index in 0..MAX_TASKS {
            if self.0[index].is_some_and(|task| ends(task.channel, task.kind)) {
                self.complete_at(signals, index, trigger);
            }
        }
    }

    pub fn notify_disconnect(&mut self, signals: &Signals, channel: ChannelKey) {
        self.complete_all(signals, Trigger::Disconnect, |key, _| key == channel);
    }

    pub fn notify_receive_data(&mut self, signals: &Signals, channel: ChannelKey, size: usize) {
        self.complete_all(signals, Trigger::ReceiveData, |key, kind| {
            key == channel && matches!(kind, TaskKind::Receive(needed) if needed <= size)
        });
    }

    /// Ends the send tasks of all channels.
    pub fn notify_send_ready(&mut self, signals: &Signals) {
        self.complete_all(signals, Trigger::SendReady, |_, kind| {
            kind == TaskKind::Send
        });
    }

    pub fn notify_send_buffer_empty(&mut self, signals: &Signals, channel: ChannelKey) {
        self.complete_all(signals, Trigger::SendBufferEmpty, |key, kind| {
            key == channel && kind == TaskKind::Flush
        });
    }

    pub fn notify_connect_ready(&mut self, signals: &Signals) {
        self.complete_all(signals, Trigger::ConnectReady, |_, kind| {
            kind == TaskKind::Connect
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ModuleId;

    #[test]
    fn the_first_trigger_counts() {
        let signals = Signals::new();
        let mut tasks = Tasks::new();
        let channel = ChannelKey::new(ModuleId::HTCS, 0);
        let other = ChannelKey::new(ModuleId::HTCS, 1);
        let small = tasks
            .begin(&signals, channel, TaskKind::Receive(4))
            .unwrap();
        let large = tasks
            .begin(&signals, channel, TaskKind::Receive(5))
            .unwrap();
        let elsewhere = tasks.begin(&signals, other, TaskKind::Receive(1)).unwrap();
        let is_done = |id: &TaskId| signals.tasks[id.index()].try_wait();

        tasks.notify_receive_data(&signals, channel, 4);
        assert!(is_done(&small) && !is_done(&large) && !is_done(&elsewhere));
        tasks.notify_disconnect(&signals, channel);
        assert!(is_done(&large) && !is_done(&elsewhere));
        assert_eq!(tasks.finish(small), Some(Trigger::ReceiveData));
        assert_eq!(tasks.finish(large), Some(Trigger::Disconnect));
        assert_eq!(tasks.finish(elsewhere), None);

        // A new task does not see the signal of an old one.
        let id = tasks.begin(&signals, channel, TaskKind::Flush).unwrap();
        assert!(!is_done(&id));
        tasks.notify_send_ready(&signals);
        tasks.notify_connect_ready(&signals);
        assert!(!is_done(&id));
        tasks.notify_send_buffer_empty(&signals, other);
        assert!(!is_done(&id));
        tasks.notify_send_buffer_empty(&signals, channel);
        assert_eq!(tasks.finish(id), Some(Trigger::SendBufferEmpty));
    }

    #[test]
    fn has_a_limit() {
        let signals = Signals::new();
        let mut tasks = Tasks::new();
        let channel = ChannelKey::new(ModuleId::HTCS, 0);
        let mut begin = || tasks.begin(&signals, channel, TaskKind::Send);
        for index in 0..MAX_TASKS {
            assert_eq!(begin().unwrap().index(), index);
        }
        assert_eq!(begin().unwrap_err(), OUT_OF_TASK);
    }
}
