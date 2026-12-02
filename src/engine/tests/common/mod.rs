//! Outils partagés par les tests du moteur.

#![allow(dead_code)]

use std::collections::BTreeMap;

use nexus_engine::{
    Balance, CableKind, DeviceId, DeviceKind, Engine, ExternalId, Externals, FilterRule, MatchMode,
    Medium, MediumFamily, PortFilter, Pos, ResourceKey, Tier,
};

pub const STONE: ResourceKey = ResourceKey(1);
pub const DIRT: ResourceKey = ResourceKey(2);
pub const CHEST: ExternalId = ExternalId(1);

/// Des coffres en mémoire, avec une place max optionnelle par coffre.
#[derive(Clone, Debug, Default)]
pub struct Chests {
    pub items: BTreeMap<(ExternalId, ResourceKey), u128>,
    pub limit: BTreeMap<ExternalId, u128>,
}

impl Chests {
    pub fn with(inventory: ExternalId, key: ResourceKey, amount: u128) -> Self {
        let mut chests = Chests::default();
        chests.items.insert((inventory, key), amount);
        chests
    }

    pub fn amount(&self, inventory: ExternalId, key: ResourceKey) -> u128 {
        self.items.get(&(inventory, key)).copied().unwrap_or(0)
    }

    pub fn total(&self) -> u128 {
        self.items.values().sum()
    }

    fn stored(&self, inventory: ExternalId) -> u128 {
        self.items.iter().filter(|((id, _), _)| *id == inventory).map(|(_, amount)| amount).sum()
    }
}

impl Externals for Chests {
    fn available(&mut self, inventory: ExternalId, key: ResourceKey, max: u128) -> u128 {
        self.amount(inventory, key).min(max)
    }

    fn space(&mut self, inventory: ExternalId, _key: ResourceKey, max: u128) -> u128 {
        match self.limit.get(&inventory) {
            Some(limit) => limit.saturating_sub(self.stored(inventory)).min(max),
            None => max,
        }
    }

    fn take(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128 {
        let stored = self.items.entry((inventory, key)).or_insert(0);
        let taken = (*stored).min(amount);
        *stored -= taken;
        taken
    }

    fn put(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128 {
        let accepted = self.space(inventory, key, amount);
        *self.items.entry((inventory, key)).or_insert(0) += accepted;
        accepted
    }

    /// Les règles « même mod » valent ici pour les clés de même parité, faute de mods.
    fn offered(&mut self, inventory: ExternalId, filter: &PortFilter) -> Vec<(ResourceKey, u128)> {
        self.items
            .iter()
            .filter(|((id, key), amount)| *id == inventory && **amount > 0 && filter.allows(*key, |rule, key| same(rule, key)))
            .map(|((_, key), amount)| (*key, *amount))
            .collect()
    }
}

fn same(rule: &FilterRule, key: ResourceKey) -> bool {
    match rule.mode {
        MatchMode::Exact => rule.key == key,
        MatchMode::Mod => rule.key.0 % 2 == key.0 % 2,
        MatchMode::Tag(_) => false,
    }
}

pub fn engine() -> Engine {
    Engine::new(Balance::default())
}

pub fn at(x: i32) -> Pos {
    Pos::new(x, 0, 0)
}

/// Une ligne de câble cuivre de `from` à `to` inclus, le long de x.
pub fn copper(engine: &mut Engine, from: i32, to: i32, tier: Tier) {
    for x in from..=to {
        engine.place_cable(at(x), CableKind::Copper(tier)).expect("bloc libre");
    }
}

/// Un lecteur de bureau alimenté, avec une disquette niveau 1 dans chaque emplacement demandé.
pub fn drive(engine: &mut Engine, pos: Pos, floppies: usize) -> DeviceId {
    let id = engine.place_device(pos, DeviceKind::DesktopDrive).expect("bloc libre");
    for index in 0..floppies {
        engine.insert_medium(id, index, Medium::new(MediumFamily::Floppy, Tier::One)).expect("emplacement libre");
    }
    engine.receive_energy(id, 1_000);
    id
}

/// Tous les objets que contiennent les supports encore dans le moteur.
pub fn stored(engine: &Engine) -> u128 {
    engine.devices().flat_map(|(_, device)| device.slots().iter().flatten()).map(Medium::used).sum()
}

pub fn run(engine: &mut Engine, chests: &mut Chests, ticks: u32) {
    for _ in 0..ticks {
        engine.tick(chests);
    }
}
