//! Index des supports par type (spec 5.2) : trouver où entre et d'où sort un objet sans parcourir
//! tous les appareils du réseau.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use crate::engine::Slot;
use crate::resource::ResourceKey;

/// Les emplacements dont le support contient chaque type. La plupart des types ne sont que
/// sur un support : le premier est rangé à part, sans allocation.
#[derive(Debug, Default)]
pub(crate) struct Holders {
    first: HashMap<ResourceKey, Slot>,
    more: HashMap<ResourceKey, Vec<Slot>>,
}

impl Holders {
    pub fn add(&mut self, key: ResourceKey, slot: Slot) {
        match self.first.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(slot);
            }
            Entry::Occupied(_) => self.more.entry(key).or_default().push(slot),
        }
    }

    pub fn remove(&mut self, key: ResourceKey, slot: Slot) {
        if self.first.get(&key) == Some(&slot) {
            let next = self.more.get_mut(&key).and_then(Vec::pop);
            match next {
                Some(next) => {
                    self.first.insert(key, next);
                    if self.more.get(&key).is_some_and(Vec::is_empty) {
                        self.more.remove(&key);
                    }
                }
                None => {
                    self.first.remove(&key);
                }
            }
        } else if let Some(list) = self.more.get_mut(&key) {
            list.retain(|&other| other != slot);
            if list.is_empty() {
                self.more.remove(&key);
            }
        }
    }

    /// Les emplacements qui contiennent `key`, dans un ordre quelconque.
    pub fn of(&self, key: ResourceKey) -> impl Iterator<Item = Slot> + '_ {
        self.first.get(&key).copied().into_iter().chain(self.more.get(&key).into_iter().flatten().copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::DeviceId;

    fn slot(device: u64, index: usize) -> Slot {
        Slot { device: DeviceId(device), index }
    }

    #[test]
    fn holders_follow_additions_and_removals() {
        let key = ResourceKey(7);
        let mut holders = Holders::default();
        holders.add(key, slot(1, 0));
        holders.add(key, slot(2, 1));
        holders.add(key, slot(3, 0));
        holders.remove(key, slot(1, 0));
        let mut found: Vec<Slot> = holders.of(key).collect();
        found.sort();
        assert_eq!(found, [slot(2, 1), slot(3, 0)]);
        holders.remove(key, slot(3, 0));
        holders.remove(key, slot(2, 1));
        assert_eq!(holders.of(key).count(), 0);
        assert!(holders.first.is_empty() && holders.more.is_empty());
    }
}
