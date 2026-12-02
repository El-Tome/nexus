//! Supports : disquette, CD, disque dur, SSD (spec 5.1).

use std::collections::BTreeMap;

use crate::balance::{Balance, Tier};
use crate::resource::ResourceKey;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MediumFamily {
    Floppy,
    Cd,
    HardDrive,
    Ssd,
}

/// Un serveur de baie (spec 6). Les serveurs de stockage rendent leurs supports disponibles au
/// réseau ; le serveur de calcul tient les commandes de l'autocraft.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ServerKind {
    /// Serveur de stockage : 4 supports.
    Storage,
    /// Serveur de stockage avancé : 8 supports.
    AdvancedStorage,
    /// Serveur de calcul : 2 processeurs et 4 barrettes de RAM, pas de support (spec 7.4).
    Compute,
    /// Module onduleur, niveau 1 ou 2 : il agrandit la réserve d'énergie de sa baie (spec 2).
    Ups(Tier),
    /// Serveur réseau : il relie son réseau à celui d'un ami (spec 11.2).
    Network,
}

impl ServerKind {
    pub const ALL: [ServerKind; 6] = [
        ServerKind::Storage,
        ServerKind::AdvancedStorage,
        ServerKind::Compute,
        ServerKind::Ups(Tier::One),
        ServerKind::Ups(Tier::Two),
        ServerKind::Network,
    ];

    /// Ses emplacements de support.
    pub const fn media(self) -> usize {
        match self {
            ServerKind::Storage => 4,
            ServerKind::AdvancedStorage => 8,
            ServerKind::Compute | ServerKind::Ups(_) | ServerKind::Network => 0,
        }
    }
}

/// Emplacements de support réservés à chaque emplacement de serveur d'une baie : ceux du plus
/// grand serveur. Le support `j` du serveur `i` est l'emplacement `i × SERVER_SLOT_MEDIA + j`.
pub const SERVER_SLOT_MEDIA: usize = 8;

impl MediumFamily {
    pub const ALL: [MediumFamily; 4] =
        [MediumFamily::Floppy, MediumFamily::Cd, MediumFamily::HardDrive, MediumFamily::Ssd];

    pub const fn index(self) -> usize {
        match self {
            MediumFamily::Floppy => 0,
            MediumFamily::Cd => 1,
            MediumFamily::HardDrive => 2,
            MediumFamily::Ssd => 3,
        }
    }
}

/// Un support et son contenu. Il garde son contenu quand on le retire d'un appareil.
///
/// La capacité et le nombre max de types se lisent dans l'équilibrage à chaque fois : si une
/// config les baisse, un support trop plein n'accepte plus rien mais ne perd rien.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Medium {
    family: MediumFamily,
    tier: Tier,
    contents: BTreeMap<ResourceKey, u128>,
    used: u128,
}

impl Medium {
    pub fn new(family: MediumFamily, tier: Tier) -> Self {
        Medium { family, tier, contents: BTreeMap::new(), used: 0 }
    }

    /// Un support rechargé depuis une sauvegarde. Les quantités nulles sont ignorées.
    pub fn with_contents(
        family: MediumFamily,
        tier: Tier,
        contents: impl IntoIterator<Item = (ResourceKey, u128)>,
    ) -> Self {
        let mut medium = Medium::new(family, tier);
        for (key, amount) in contents {
            if amount > 0 {
                *medium.contents.entry(key).or_insert(0) += amount;
                medium.used += amount;
            }
        }
        medium
    }

    pub fn family(&self) -> MediumFamily {
        self.family
    }

    pub fn tier(&self) -> Tier {
        self.tier
    }

    /// Objets stockés, tous types confondus.
    pub fn used(&self) -> u128 {
        self.used
    }

    pub fn capacity(&self, balance: &Balance) -> u128 {
        balance.medium(self.family, self.tier).capacity
    }

    pub fn max_types(&self, balance: &Balance) -> usize {
        balance.medium(self.family, self.tier).max_types
    }

    pub fn amount(&self, key: ResourceKey) -> u128 {
        self.contents.get(&key).copied().unwrap_or(0)
    }

    pub fn type_count(&self) -> usize {
        self.contents.len()
    }

    pub fn contents(&self) -> impl Iterator<Item = (ResourceKey, u128)> + '_ {
        self.contents.iter().map(|(&key, &amount)| (key, amount))
    }

    /// Combien d'objets `key` ce support accepterait, au plus `max`.
    pub fn room_for(&self, balance: &Balance, key: ResourceKey, max: u128) -> u128 {
        let capacity = self.capacity(balance);
        if self.used >= capacity {
            return 0;
        }
        if !self.contents.contains_key(&key) && self.contents.len() >= self.max_types(balance) {
            return 0;
        }
        (capacity - self.used).min(max)
    }

    /// Range jusqu'à `max` objets `key` et renvoie combien sont entrés.
    pub fn insert(&mut self, balance: &Balance, key: ResourceKey, max: u128) -> u128 {
        let amount = self.room_for(balance, key, max);
        if amount > 0 {
            *self.contents.entry(key).or_insert(0) += amount;
            self.used += amount;
        }
        amount
    }

    /// Retire jusqu'à `max` objets `key` et renvoie combien sont sortis.
    pub fn extract(&mut self, key: ResourceKey, max: u128) -> u128 {
        let Some(stored) = self.contents.get_mut(&key) else {
            return 0;
        };
        let amount = (*stored).min(max);
        *stored -= amount;
        if *stored == 0 {
            self.contents.remove(&key);
        }
        self.used -= amount;
        amount
    }

    /// Passe au niveau suivant de la même famille en gardant le contenu (spec 5.1). Renvoie
    /// `false` au niveau 3.
    pub fn upgrade(&mut self) -> bool {
        match self.tier.next() {
            Some(next) => {
                self.tier = next;
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STONE: ResourceKey = ResourceKey(1);

    #[test]
    fn a_floppy_holds_its_capacity_and_no_more() {
        let balance = Balance::default();
        let mut floppy = Medium::new(MediumFamily::Floppy, Tier::One);
        assert_eq!(floppy.capacity(&balance), 512);
        assert_eq!(floppy.insert(&balance, STONE, 600), 512);
        assert_eq!(floppy.insert(&balance, STONE, 1), 0);
        assert_eq!(floppy.extract(STONE, 12), 12);
        assert_eq!(floppy.used(), 500);
    }

    #[test]
    fn a_new_type_needs_a_free_type_slot() {
        let balance = Balance::default();
        let mut floppy = Medium::new(MediumFamily::Floppy, Tier::One);
        for key in 0..16 {
            assert_eq!(floppy.insert(&balance, ResourceKey(key), 1), 1);
        }
        assert_eq!(floppy.room_for(&balance, ResourceKey(16), 1), 0);
        assert_eq!(floppy.insert(&balance, ResourceKey(0), 5), 5, "a stored type still fits");
        floppy.extract(ResourceKey(3), 1);
        assert_eq!(floppy.type_count(), 15);
        assert_eq!(floppy.insert(&balance, ResourceKey(16), 1), 1, "emptying a type frees its slot");
    }

    #[test]
    fn upgrading_keeps_the_contents() {
        let balance = Balance::default();
        let mut floppy = Medium::new(MediumFamily::Floppy, Tier::One);
        floppy.insert(&balance, STONE, 512);
        assert!(floppy.upgrade());
        assert_eq!(floppy.tier(), Tier::Two);
        assert_eq!(floppy.amount(STONE), 512);
        assert_eq!(floppy.room_for(&balance, STONE, u128::MAX), 512);
        assert!(floppy.upgrade());
        assert!(!floppy.upgrade());
    }

    #[test]
    fn a_lowered_capacity_never_loses_items() {
        let mut balance = Balance::default();
        let mut floppy = Medium::new(MediumFamily::Floppy, Tier::One);
        floppy.insert(&balance, STONE, 500);
        balance.media[MediumFamily::Floppy.index()][0].capacity = 100;
        assert_eq!(floppy.room_for(&balance, STONE, 1), 0);
        assert_eq!(floppy.amount(STONE), 500);
        assert_eq!(floppy.extract(STONE, 500), 500);
    }
}
