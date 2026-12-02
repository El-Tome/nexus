//! Le voyant rouge des câbles hors de portée (spec 1.2) : la propriété `out_of_range` des blocs
//! de câble suit la topologie du moteur.
//!
//! Le bloc garde sa propriété dans le monde. Au chargement, on ne sait pas lesquels étaient
//! rouges : chaque câble est revu une fois. Un bloc dans un chunk non chargé attend qu'il le soit.

use std::collections::{BTreeSet, HashSet};
use std::ops::Bound::{Excluded, Unbounded};

use mod_api::ServerHost;
use nexus_engine::{Engine, Pos};

use crate::world::host_ref;

/// La propriété d'état déclarée par les câbles (`data/nexus/horizon/block/copper_cable_*.json`).
const PROPERTY: &str = "out_of_range";
/// `Block.UPDATE_CLIENTS` : les joueurs voient le changement ; les voisins ne sont pas prévenus,
/// puisque seul l'affichage change.
const UPDATE_CLIENTS: i32 = 2;
/// Blocs revus par tick, au plus.
const WRITES_PER_TICK: usize = 256;
/// Les blocs des chunks non chargés sont réessayés tous les tant de ticks.
const RETRY_TICKS: u64 = 20;

#[derive(Default)]
pub struct Indicators {
    /// La version de topologie déjà reportée sur les blocs (0 : aucune depuis le chargement).
    seen: u64,
    /// Les câbles qui doivent être en rouge.
    red: HashSet<Pos>,
    /// Les câbles dont le bloc reste à mettre à jour.
    pending: BTreeSet<Pos>,
    /// Où reprendre dans `pending` : chaque câble finit par passer, même si ceux d'avant sont
    /// dans des chunks non chargés.
    cursor: Option<Pos>,
    ticks: u64,
}

impl Indicators {
    /// Après le tick du moteur : note ce qui a changé et met à jour quelques blocs.
    pub fn sync(&mut self, host: &mut dyn ServerHost, engine: &mut Engine) {
        self.ticks += 1;
        let version = engine.topology_version();
        let changed = version != self.seen;
        if changed {
            if self.seen == 0 {
                self.pending.extend(engine.cables().map(|(pos, _)| pos));
            }
            let now: HashSet<Pos> = engine.topology().out_of_range().iter().copied().collect();
            self.pending.extend(now.symmetric_difference(&self.red).copied());
            self.red = now;
            self.seen = version;
        }
        if self.pending.is_empty() || (!changed && self.ticks % RETRY_TICKS != 0) {
            return;
        }
        let Some(level) = host.level(host.dimension()) else { return };
        // La suite après le curseur, puis le début : chaque câble en attente une fois.
        let batch: Vec<Pos> = match self.cursor {
            Some(cursor) => self
                .pending
                .range((Excluded(cursor), Unbounded))
                .chain(self.pending.range(..=cursor))
                .take(WRITES_PER_TICK)
                .copied()
                .collect(),
            None => self.pending.iter().take(WRITES_PER_TICK).copied().collect(),
        };
        self.cursor = batch.last().copied();
        for pos in batch {
            let at = [pos.x, pos.y, pos.z];
            if engine.cable(pos).is_none() {
                self.pending.remove(&pos);
            } else if level.is_loaded(host_ref(host), at) {
                let value = if self.red.contains(&pos) { "true" } else { "false" };
                host.set_block_property_with(at, PROPERTY, value, UPDATE_CLIENTS);
                self.pending.remove(&pos);
            }
        }
    }
}
