// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// An unordered map of at most `N` entries that only needs `K: Eq`.
#[derive(Clone, Debug)]
pub struct BoundedMap<K, V, const N: usize> {
    entries: [Option<(K, V)>; N],
}

impl<K: Eq, V, const N: usize> BoundedMap<K, V, N> {
    pub const fn new() -> Self {
        Self {
            entries: [const { None }; N],
        }
    }

    fn position(&self, key: &K) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.as_ref().is_some_and(|(k, _)| k == key))
    }

    #[doc(alias = "Find")]
    pub fn get(&self, key: &K) -> Option<&V> {
        self.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.iter_mut().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    pub fn is_full(&self) -> bool {
        self.entries.iter().all(Option::is_some)
    }

    /// Adds an entry. Hands the value back if the key exists or the map is full.
    #[doc(alias = "Emplace")]
    pub fn insert(&mut self, key: K, value: V) -> Result<(), V> {
        if self.position(&key).is_some() {
            return Err(value);
        }
        match self.entries.iter_mut().find(|entry| entry.is_none()) {
            Some(entry) => {
                *entry = Some((key, value));
                Ok(())
            }
            None => Err(value),
        }
    }

    /// Adds or replaces an entry. Hands the value back if the map is full.
    pub fn insert_or_assign(&mut self, key: K, value: V) -> Result<(), V> {
        match self.get_mut(&key) {
            Some(current) => {
                *current = value;
                Ok(())
            }
            None => self.insert(key, value),
        }
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let index = self.position(key)?;
        self.entries[index].take().map(|(_, value)| value)
    }

    #[doc(alias = "RemoveAll")]
    pub fn clear(&mut self) {
        self.entries.fill_with(|| None);
    }

    /// Keeps the entries for which `keep` returns true.
    #[doc(alias = "RemoveIf")]
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &mut V) -> bool) {
        for entry in &mut self.entries {
            if let Some((key, value)) = entry
                && !keep(key, value)
            {
                *entry = None;
            }
        }
    }

    #[doc(alias = "ForEach")]
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries
            .iter()
            .flatten()
            .map(|(key, value)| (key, value))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&K, &mut V)> {
        self.entries
            .iter_mut()
            .flatten()
            .map(|(key, value)| (&*key, value))
    }
}

impl<K: Eq, V, const N: usize> Default for BoundedMap<K, V, N> {
    fn default() -> Self {
        Self::new()
    }
}
