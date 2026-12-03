//! Ce que les câbles montrent de la topologie du moteur : le voyant rouge des câbles hors de
//! portée (spec 1.2), et pour un faisceau le côté où il continue et son épaisseur, qui baisse à
//! mesure que les appareils prennent ses brins (spec 1.3).
//!
//! Le bloc garde ses propriétés dans le monde. Au chargement, on ne sait pas ce qu'elles valaient :
//! chaque câble est revu une fois. Un bloc dans un chunk non chargé attend qu'il le soit.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Bound::{Excluded, Unbounded};

use mod_api::ServerHost;
use nexus_engine::{BundleView, CableKind, Engine, Pos, Side};

use crate::world::{host_ref, side_name};

/// Les propriétés d'état déclarées par les câbles cuivre et le faisceau
/// (`data/nexus/horizon/block/`).
const OUT_OF_RANGE: &str = "out_of_range";
const TO: &str = "to";
const SIZE: &str = "size";
/// `Block.UPDATE_CLIENTS` : les joueurs voient le changement ; les voisins ne sont pas prévenus,
/// puisque seul l'affichage change.
const UPDATE_CLIENTS: i32 = 2;
/// Blocs revus par tick, au plus.
const WRITES_PER_TICK: usize = 256;
/// Les blocs des chunks non chargés sont réessayés tous les tant de ticks.
const RETRY_TICKS: u64 = 20;

/// L'allure d'un bloc de faisceau : où il continue, et son épaisseur de 1 (presque plus de brins)
/// à 4 (tous ses brins).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BundleLook {
    to: Option<Side>,
    size: u8,
}

impl BundleLook {
    fn of(view: BundleView) -> BundleLook {
        let size = match view.total {
            0 => 4,
            total => (view.free * 4).div_ceil(total).clamp(1, 4) as u8,
        };
        BundleLook { to: view.next, size }
    }
}

#[derive(Default)]
pub struct Indicators {
    /// La version de topologie déjà reportée sur les blocs (0 : aucune depuis le chargement).
    seen: u64,
    /// Les câbles qui doivent être en rouge.
    red: HashSet<Pos>,
    bundles: HashMap<Pos, BundleLook>,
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
            let topology = engine.topology();
            let now: HashSet<Pos> = topology.out_of_range().iter().copied().collect();
            self.pending.extend(now.symmetric_difference(&self.red).copied());
            self.red = now;
            let looks: HashMap<Pos, BundleLook> = topology.bundles().map(|(pos, view)| (pos, BundleLook::of(view))).collect();
            self.pending.extend(looks.iter().filter(|(pos, look)| self.bundles.get(pos) != Some(look)).map(|(pos, _)| *pos));
            self.bundles = looks;
            self.seen = version;
        }
        if self.pending.is_empty() || (!changed && !self.ticks.is_multiple_of(RETRY_TICKS)) {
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
            let cable = engine.cable(pos);
            if matches!(cable, None | Some(CableKind::Fiber(_))) {
                // La fibre n'a pas de voyant : elle n'a pas de longueur max.
                self.pending.remove(&pos);
                continue;
            }
            if !level.is_loaded(host_ref(host), at) {
                continue;
            }
            let red = if self.red.contains(&pos) { "true" } else { "false" };
            host.set_block_property_with(at, OUT_OF_RANGE, red, UPDATE_CLIENTS);
            if let (Some(CableKind::Bundle(_)), Some(look)) = (cable, self.bundles.get(&pos)) {
                host.set_block_property_with(at, TO, look.to.map_or("none", side_name), UPDATE_CLIENTS);
                host.set_block_property_with(at, SIZE, &look.size.to_string(), UPDATE_CLIENTS);
            }
            self.pending.remove(&pos);
        }
    }
}
