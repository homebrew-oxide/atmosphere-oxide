// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Giving up time for other threads.

use ams_svc::YieldType;

use super::{ProcessStatus, Relaxed, Scheduler, ThreadStatus};
use crate::arena::Index;
use crate::cpu::{CoreId, Priority};

impl ThreadStatus {
    /// Returns true if a yield would change nothing. This is cheap and needs no
    /// lock, so that threads can yield in a loop.
    pub fn is_yield_useless(&self, process: &ProcessStatus) -> bool {
        self.yield_count.load(Relaxed) == process.scheduled_count()
    }
}

impl Scheduler {
    /// Returns whether a thread may be moved away from a core on which `running`
    /// runs.
    fn allows_migration(&self, running: Option<Index>) -> bool {
        running.is_none_or(|running| {
            self.threads.at(running).priority >= Priority::HIGHEST_WITH_MIGRATION
        })
    }

    /// Lets other threads run before the current one.
    pub fn yield_current_thread(&mut self, kind: YieldType) {
        let current = self.current();
        if !self.is_runnable(current) {
            return;
        }
        let Some(core) = self.threads.at(current).core else {
            return;
        };
        let is_done = match kind {
            YieldType::WITHOUT_CORE_MIGRATION => self.yield_on_core(current),
            YieldType::WITH_CORE_MIGRATION => self.yield_with_migration(current, core),
            YieldType::TO_ANY_THREAD => self.yield_to_any(current, core),
            _ => return,
        };
        if is_done {
            self.is_update_needed = true;
        }
    }

    /// Remembers that yields are useless until something changes for the
    /// process.
    fn set_yield_useless(&mut self, thread: Index) {
        let status = self.threads.at(thread).status;
        if let Some(process) = self.process_of(thread) {
            status
                .yield_count
                .store(process.status.scheduled_count(), Relaxed);
        }
    }

    fn move_to_back(&mut self, thread: Index) -> Option<Index> {
        let next = self.queue.move_to_scheduled_back(&mut self.threads, thread);
        self.note_change(thread);
        next
    }

    #[doc(alias = "YieldWithoutCoreMigration")]
    fn yield_on_core(&mut self, current: Index) -> bool {
        let is_done = self.move_to_back(current) != Some(current);
        if !is_done {
            self.set_yield_useless(current);
        }
        is_done
    }

    #[doc(alias = "YieldWithCoreMigration")]
    fn yield_with_migration(&mut self, current: Index, core: CoreId) -> bool {
        let next = self
            .move_to_back(current)
            .filter(|&thread| thread != current);
        let priority = self.threads.at(current).priority;
        let mut recheck = false;
        let mut moved = false;
        let mut suggested = self.queue.suggested_front(core);
        while let Some(thread) = suggested {
            let entry = self.threads.at(thread);
            let running = entry.core.and_then(|core| self.cores[core.index()].highest);
            if running != Some(thread) {
                let next_is_older = next.is_some_and(|next| {
                    self.threads.at(next).last_scheduled_tick < entry.last_scheduled_tick
                });
                if entry.priority > priority || entry.priority == priority && next_is_older {
                    break;
                }
                if self.allows_migration(running) {
                    self.migrate(thread, Some(core), true);
                    self.note_change(thread);
                    moved = true;
                    break;
                }
                recheck = true;
            }
            suggested = self.queue.suggested_next(&self.threads, core, thread);
        }

        let is_done = moved || next.is_some();
        if !is_done && !recheck {
            self.set_yield_useless(current);
        }
        is_done
    }

    #[doc(alias = "YieldToAnyThread")]
    fn yield_to_any(&mut self, current: Index, core: CoreId) -> bool {
        self.migrate(current, None, false);
        self.note_change(current);
        if self.queue.scheduled_front(core).is_some() {
            return true;
        }
        let mut suggested = self.queue.suggested_front(core);
        while let Some(thread) = suggested {
            let old_core = self.threads.at(thread).core;
            let top = old_core.and_then(|core| self.queue.scheduled_front(core));
            if top != Some(thread) {
                if self.allows_migration(top) {
                    self.migrate(thread, Some(core), false);
                    self.note_change(thread);
                }
                break;
            }
            suggested = self.queue.suggested_next(&self.threads, core, thread);
        }
        if suggested == Some(current) {
            self.set_yield_useless(current);
            return false;
        }
        true
    }

    /// Lets the next thread with a priority run on a core. The kernel calls this
    /// periodically, so that threads with that priority share the time.
    #[doc(alias = "RotateScheduledQueue")]
    pub fn rotate_queue(&mut self, core: CoreId, priority: Priority) {
        let top = self.queue.scheduled_front_at(core, priority);
        let next = top.and_then(|top| {
            let next = self.queue.move_to_scheduled_back(&mut self.threads, top)?;
            if next != top {
                self.note_change(top);
                self.note_change(next);
            }
            Some(next).filter(|&next| next != top)
        });

        // Take over a thread with this priority that waits for another core.
        let mut suggested = self.queue.suggested_front_at(core, priority);
        while let Some(thread) = suggested {
            let entry = self.threads.at(thread);
            let top_there = entry.core.and_then(|core| self.queue.scheduled_front(core));
            if top_there != Some(thread) {
                if next.is_some_and(|next| {
                    self.threads.at(next).last_scheduled_tick < entry.last_scheduled_tick
                }) {
                    break;
                }
                if self.allows_migration(top_there) {
                    self.migrate(thread, Some(core), true);
                    self.note_change(thread);
                    break;
                }
            }
            suggested = self.queue.same_priority_next(&self.threads, core, thread);
        }

        self.take_over_better(core, priority);
        self.is_update_needed = true;
    }

    /// Takes over a more important thread from another core, if this one has
    /// nothing better than `priority`.
    fn take_over_better(&mut self, core: CoreId, priority: Priority) {
        let mut best = self.queue.scheduled_front(core);
        if best.is_some() && best == self.current {
            best = best.and_then(|best| self.queue.scheduled_next(&self.threads, core, best));
        }
        let Some(best) = best.map(|best| self.threads.at(best).priority) else {
            return;
        };
        if best < priority {
            return;
        }
        let mut suggested = self.queue.suggested_front(core);
        while let Some(thread) = suggested {
            let entry = self.threads.at(thread);
            if entry.priority >= best {
                return;
            }
            let top_there = entry.core.and_then(|core| self.queue.scheduled_front(core));
            if top_there != Some(thread) && self.allows_migration(top_there) {
                self.migrate(thread, Some(core), true);
                self.note_change(thread);
                return;
            }
            suggested = self.queue.suggested_next(&self.threads, core, thread);
        }
    }
}
