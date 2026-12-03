//! Les ports d'entrée et de sortie (spec 9.1) : des machines posées contre un inventaire.
//!
//! Le moteur tient la cadence d'un port et choisit son travail ; la couche de jeu lit
//! l'inventaire visé et juge les règles qui demandent le jeu (le mod d'un objet, ses tags).

use crate::engine::{ExternalId, PlanId, TransferId};
use crate::resource::ResourceKey;
pub use crate::topology::Side;

/// Comment une règle compare un objet à celui de sa case.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MatchMode {
    /// Le même objet, composants compris.
    Exact,
    /// Un objet du même mod.
    Mod,
    /// Un objet de ce tag (`minecraft:logs`).
    Tag(String),
}

/// Une case de filtre : un objet, et la façon de le comparer.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FilterRule {
    pub key: ResourceKey,
    pub mode: MatchMode,
}

/// Le nombre de cases de filtre d'un port.
pub const FILTER_CELLS: usize = 9;

/// Le filtre d'un port : [`FILTER_CELLS`] cases, chacune vide ou avec une règle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortFilter {
    /// Liste blanche : seuls les objets des règles passent. Liste noire : tout sauf eux. Un port
    /// d'entrée neuf est en liste noire vide : il prend tout.
    pub whitelist: bool,
    cells: Vec<Option<FilterRule>>,
}

impl Default for PortFilter {
    fn default() -> Self {
        PortFilter { whitelist: false, cells: vec![None; FILTER_CELLS] }
    }
}

impl PortFilter {
    /// Un filtre de ces cases (les cases au-delà de [`FILTER_CELLS`] sont ignorées).
    pub fn new(whitelist: bool, cells: impl IntoIterator<Item = Option<FilterRule>>) -> Self {
        let mut filter = PortFilter { whitelist, ..PortFilter::default() };
        for (slot, rule) in filter.cells.iter_mut().zip(cells) {
            *slot = rule;
        }
        filter
    }

    pub fn cells(&self) -> &[Option<FilterRule>] {
        &self.cells
    }

    pub fn set(&mut self, cell: usize, rule: Option<FilterRule>) {
        if let Some(slot) = self.cells.get_mut(cell) {
            *slot = rule;
        }
    }

    /// Ce filtre laisse-t-il passer `key` ? `matches(rule, key)` dit si l'objet répond à une
    /// règle : le moteur ne sait comparer que des objets exacts, le mod et le tag sont l'affaire
    /// du jeu.
    pub fn allows(&self, key: ResourceKey, mut matches: impl FnMut(&FilterRule, ResourceKey) -> bool) -> bool {
        let hit = self.cells.iter().flatten().any(|rule| matches(rule, key));
        hit == self.whitelist
    }

    /// Les objets exacts des cases, dans l'ordre et sans doublon : ce qu'un port de sortie pousse.
    pub fn exact_keys(&self) -> Vec<ResourceKey> {
        let mut keys: Vec<ResourceKey> = Vec::new();
        for rule in self.cells.iter().flatten().filter(|rule| rule.mode == MatchMode::Exact) {
            if !keys.contains(&rule.key) {
                keys.push(rule.key);
            }
        }
        keys
    }
}

/// Un port : son côté, son filtre (sauvegardés), et sa cadence.
#[derive(Clone, Debug)]
pub struct Port {
    face: Side,
    filter: PortFilter,
    /// L'inventaire visé, donné par la couche de jeu ; `None` tant qu'il n'est pas connu.
    pub(crate) target: Option<ExternalId>,
    pub(crate) transfer: Option<TransferId>,
    /// Le tick où le port cherchera du travail.
    pub(crate) due: u64,
    /// L'attente actuelle entre deux recherches, en ticks : 1, puis doublée à chaque recherche
    /// vaine, jusqu'à une seconde.
    pub(crate) delay: u64,
    /// La prochaine case d'un port de sortie à essayer.
    pub(crate) next_export: usize,
    /// Un port de sortie qui commande ce qui manque dans le réseau (spec 9.1).
    pub(crate) auto_order: bool,
    /// La commande qu'il a demandée, dont le plan se calcule.
    pub(crate) plan: Option<PlanId>,
    /// Coupé par un planificateur voisin (spec 9.2) : il ne cherche plus de travail.
    pub(crate) paused: bool,
    /// Un port de sortie : les objets connus qui répondent à ses cases « mod » ou « tag »,
    /// tenus à jour par la couche de jeu (le moteur ne connaît ni les mods ni les tags).
    pub(crate) candidates: Vec<ResourceKey>,
}

impl Port {
    pub fn new(face: Side, filter: PortFilter) -> Self {
        Port {
            face,
            filter,
            target: None,
            transfer: None,
            due: 0,
            delay: 1,
            next_export: 0,
            auto_order: false,
            plan: None,
            paused: false,
            candidates: Vec::new(),
        }
    }

    /// Coupé par un planificateur.
    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Le côté vers l'inventaire visé.
    pub fn face(&self) -> Side {
        self.face
    }

    pub fn filter(&self) -> &PortFilter {
        &self.filter
    }

    pub(crate) fn configure(&mut self, face: Side, filter: PortFilter) {
        self.face = face;
        self.filter = filter;
    }

    /// Commande-t-il ce qui manque ?
    pub fn auto_order(&self) -> bool {
        self.auto_order
    }

    /// Le transfert en cours, s'il y en a un.
    pub fn transfer(&self) -> Option<TransferId> {
        self.transfer
    }

    /// L'attente entre deux recherches de travail, en ticks : 1 quand le port travaille, 20 (une
    /// fois par seconde) quand il ne trouve rien depuis un moment.
    pub fn idle_delay(&self) -> u64 {
        self.delay
    }
}
