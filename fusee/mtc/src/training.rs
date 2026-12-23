// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use bytemuck::{Pod, Zeroable};

/// What to train, or nothing for a normal change of the speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(transparent)]
pub(crate) struct Training(pub(crate) u32);

impl Training {
    pub(crate) const NONE: Self = Self(0);
    #[doc(alias = "CA_TRAINING")]
    pub(crate) const COMMAND: Self = Self(1 << 0);
    #[doc(alias = "CA_VREF_TRAINING")]
    pub(crate) const COMMAND_VREF: Self = Self(1 << 1);
    #[doc(alias = "QUSE_TRAINING")]
    pub(crate) const QUSE: Self = Self(1 << 2);
    #[doc(alias = "QUSE_VREF_TRAINING")]
    pub(crate) const QUSE_VREF: Self = Self(1 << 3);
    #[doc(alias = "WRITE_TRAINING")]
    pub(crate) const WRITE: Self = Self(1 << 4);
    #[doc(alias = "WRITE_VREF_TRAINING")]
    pub(crate) const WRITE_VREF: Self = Self(1 << 5);
    #[doc(alias = "READ_TRAINING")]
    pub(crate) const READ: Self = Self(1 << 6);
    #[doc(alias = "READ_VREF_TRAINING")]
    pub(crate) const READ_VREF: Self = Self(1 << 7);
    #[doc(alias = "TRAIN_SECOND_RANK")]
    pub(crate) const SECOND_RANK: Self = Self(1 << 8);
    #[doc(alias = "BIT_LEVEL_TRAINING")]
    pub(crate) const BIT_LEVEL: Self = Self(1 << 9);

    pub(crate) const ANY_COMMAND: Self = Self::COMMAND.or(Self::COMMAND_VREF);
    pub(crate) const ANY_QUSE: Self = Self::QUSE.or(Self::QUSE_VREF);
    pub(crate) const ANY_DATA: Self = Self::WRITE
        .or(Self::WRITE_VREF)
        .or(Self::READ)
        .or(Self::READ_VREF);

    pub(crate) const fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) const fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub(crate) const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Returns true if at least one of the given kinds is included.
    pub(crate) const fn has(self, kinds: Self) -> bool {
        self.0 & kinds.0 != 0
    }

    /// Returns the runs that are necessary for everything that needs a training.
    pub(crate) fn runs(self, ranks: usize) -> impl Iterator<Item = Self> {
        let select = |kinds: Self| self.and(kinds.or(Self::BIT_LEVEL));
        let has_two_ranks = ranks == 2;
        let command = self.has(Self::ANY_COMMAND);
        let quse = self.has(Self::ANY_QUSE);
        let runs = [
            (command, select(Self::ANY_COMMAND)),
            (
                command && has_two_ranks,
                select(Self::ANY_COMMAND.or(Self::SECOND_RANK)),
            ),
            (quse, select(Self::ANY_QUSE)),
            (quse && has_two_ranks, select(Self::QUSE)),
            (self.has(Self::ANY_DATA), select(Self::ANY_DATA)),
        ];
        runs.into_iter()
            .filter_map(|(is_needed, training)| is_needed.then_some(training))
    }

    /// Returns the value for `TRAINING_CMD` that starts the training.
    pub(crate) fn command(self) -> u32 {
        const START: u32 = 1 << 31;
        let bits = [
            (Self::COMMAND, 1),
            (Self::COMMAND_VREF, 5),
            (Self::QUSE, 4),
            (Self::QUSE_VREF, 8),
            (Self::WRITE, 3),
            (Self::WRITE_VREF, 6),
            (Self::READ, 2),
            (Self::READ_VREF, 7),
        ];
        let wanted = bits.iter().filter(|(kind, _)| self.has(*kind));
        wanted.fold(START, |command, (_, bit)| command | 1 << bit)
    }
}
