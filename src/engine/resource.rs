//! Types de ressources internalisés (conception, « Modèle de données »).

use std::collections::HashMap;
use std::hash::Hash;

/// Identifiant compact d'un type de ressource (objet + composants), partagé par tout le moteur.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ResourceKey(pub u32);

/// Associe chaque identité de ressource du jeu à une [`ResourceKey`], stable pour la session.
///
/// Le moteur ne manipule que des clés ; la couche de jeu garde l'interner et traduit dans les
/// deux sens.
#[derive(Clone, Debug)]
pub struct Interner<K> {
    keys: HashMap<K, ResourceKey>,
    values: Vec<K>,
}

impl<K> Default for Interner<K> {
    fn default() -> Self {
        Interner { keys: HashMap::new(), values: Vec::new() }
    }
}

impl<K: Clone + Eq + Hash> Interner<K> {
    pub fn new() -> Self {
        Self::default()
    }

    /// La clé de `value`, créée à la première rencontre.
    pub fn intern(&mut self, value: &K) -> ResourceKey {
        if let Some(&key) = self.keys.get(value) {
            return key;
        }
        let index = u32::try_from(self.values.len()).expect("plus de 4 milliards de types");
        let key = ResourceKey(index);
        self.values.push(value.clone());
        self.keys.insert(value.clone(), key);
        key
    }

    pub fn get(&self, value: &K) -> Option<ResourceKey> {
        self.keys.get(value).copied()
    }

    pub fn resolve(&self, key: ResourceKey) -> Option<&K> {
        self.values.get(key.0 as usize)
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_value_gets_the_same_key() {
        let mut interner = Interner::new();
        let stone = interner.intern(&"minecraft:stone");
        let dirt = interner.intern(&"minecraft:dirt");
        assert_ne!(stone, dirt);
        assert_eq!(interner.intern(&"minecraft:stone"), stone);
        assert_eq!(interner.resolve(dirt), Some(&"minecraft:dirt"));
        assert_eq!(interner.get(&"minecraft:sand"), None);
        assert_eq!(interner.len(), 2);
    }
}
