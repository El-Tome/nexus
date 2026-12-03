//! L'autocraft (spec 7 et 8) : programmes, pièces des serveurs de calcul et calcul du plan.
//!
//! Le calcul du plan ne touche pas au moteur : il reçoit les programmes du réseau et le stock des
//! objets qui peuvent servir, et rend un plan ou la liste des manques. Il tourne donc aussi bien
//! sur le thread de tick (tests, petits plans) que sur un worker. Les commandes, qui déplacent
//! des objets, sont dans `engine/orders.rs`.

use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use crate::resource::ResourceKey;

/// Ce que fait un programme, et donc qui l'exécute (spec 7.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProgramKind {
    /// Une recette d'établi : un fabricateur l'exécute, sans machine externe.
    Craft,
    /// Des entrées et des sorties libres, pour une machine d'un autre mod (par un automate).
    Processing,
}

/// Un programme : ce qu'une exécution consomme et ce qu'elle produit. La première sortie est le
/// produit ; les autres sont des sous-produits, rangés dans le réseau (un seau vide, par exemple).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Program {
    kind: ProgramKind,
    inputs: Vec<(ResourceKey, u128)>,
    outputs: Vec<(ResourceKey, u128)>,
    /// Le plus haut est essayé d'abord (spec 7.2).
    priority: i32,
    /// Crafts à probabilité (spec 7.3) : la chance qu'un essai donne ses sorties, en millionièmes
    /// (1 000 000 = toujours, la valeur par défaut).
    chance: u32,
    /// Essais max d'un craft à probabilité : ce facteur × N ÷ p (spec 7.3, 3 par défaut).
    max_tries: u32,
    /// Un traitement : la face de la machine par où entre chaque ingrédient qui en a une
    /// (spec 7.5) ; les autres entrent par la face qui touche l'automate. Triées par objet.
    faces: Vec<(ResourceKey, crate::topology::Side)>,
}

/// Une chance certaine, en millionièmes.
pub const CERTAIN: u32 = 1_000_000;
/// Essais max d'un craft à probabilité : ce facteur × N ÷ p (spec 7.3).
pub const MAX_TRIES_FACTOR: u128 = 3;

impl Program {
    /// Regroupe les doublons et retire les quantités nulles. `None` sans sortie, ou pour une
    /// recette d'établi sans entrée : un programme ne crée rien à partir de rien.
    pub fn new(
        kind: ProgramKind,
        inputs: impl IntoIterator<Item = (ResourceKey, u128)>,
        outputs: impl IntoIterator<Item = (ResourceKey, u128)>,
    ) -> Option<Program> {
        let inputs = merged(inputs);
        let outputs = merged(outputs);
        if outputs.is_empty() || inputs.is_empty() {
            return None;
        }
        Some(Program { kind, inputs, outputs, priority: 0, chance: CERTAIN, max_tries: MAX_TRIES_FACTOR as u32, faces: Vec::new() })
    }

    pub fn with_priority(mut self, priority: i32) -> Program {
        self.priority = priority;
        self
    }

    /// Un traitement dont les sorties n'arrivent qu'avec cette chance, en millionièmes (bornée
    /// entre 1 et [`CERTAIN`]). Une recette d'établi est toujours certaine.
    pub fn with_chance(mut self, chance: u32) -> Program {
        if self.kind == ProgramKind::Processing {
            self.chance = chance.clamp(1, CERTAIN);
        }
        self
    }

    pub fn chance(&self) -> u32 {
        self.chance
    }

    /// Un traitement qui peut aller jusqu'à `factor` × N ÷ p essais (borné entre 1 et 100).
    pub fn with_max_tries(mut self, factor: u32) -> Program {
        if self.kind == ProgramKind::Processing {
            self.max_tries = factor.clamp(1, 100);
        }
        self
    }

    /// Le facteur d'essais max (spec 7.3).
    pub fn max_tries(&self) -> u32 {
        self.max_tries
    }

    /// Un traitement dont ces ingrédients entrent par ces faces de la machine. Seuls comptent
    /// ses ingrédients, une face chacun (la première donnée).
    pub fn with_faces(mut self, faces: impl IntoIterator<Item = (ResourceKey, crate::topology::Side)>) -> Program {
        if self.kind != ProgramKind::Processing {
            return self;
        }
        let mut chosen: Vec<(ResourceKey, crate::topology::Side)> = Vec::new();
        for (key, side) in faces {
            if self.inputs.iter().any(|&(input, _)| input == key) && !chosen.iter().any(|&(other, _)| other == key) {
                chosen.push((key, side));
            }
        }
        chosen.sort_by_key(|&(key, _)| key);
        self.faces = chosen;
        self
    }

    /// Les faces choisies, par ingrédient.
    pub fn faces(&self) -> &[(ResourceKey, crate::topology::Side)] {
        &self.faces
    }

    /// La face de la machine par où entre cet ingrédient, s'il en a une.
    pub fn input_face(&self, key: ResourceKey) -> Option<crate::topology::Side> {
        self.faces.iter().find(|&&(input, _)| input == key).map(|&(_, side)| side)
    }

    /// Un craft à probabilité.
    pub fn uncertain(&self) -> bool {
        self.chance < CERTAIN
    }

    /// Les essais prévus pour obtenir `amount` objets `key` : N ÷ p, arrondi au supérieur.
    pub fn tries_for(&self, key: ResourceKey, amount: u128) -> u128 {
        let per = self.yields(key).max(1);
        (amount * u128::from(CERTAIN)).div_ceil(per * u128::from(self.chance))
    }

    pub fn kind(&self) -> ProgramKind {
        self.kind
    }

    pub fn inputs(&self) -> &[(ResourceKey, u128)] {
        &self.inputs
    }

    pub fn outputs(&self) -> &[(ResourceKey, u128)] {
        &self.outputs
    }

    pub fn priority(&self) -> i32 {
        self.priority
    }

    /// Le produit : la première sortie.
    pub fn product(&self) -> (ResourceKey, u128) {
        self.outputs[0]
    }

    /// Combien d'objets `key` une exécution produit.
    pub fn yields(&self, key: ResourceKey) -> u128 {
        self.outputs.iter().filter(|(output, _)| *output == key).map(|(_, amount)| amount).sum()
    }
}

/// Les quantités par objet, dans l'ordre de première apparition, sans zéro.
fn merged(items: impl IntoIterator<Item = (ResourceKey, u128)>) -> Vec<(ResourceKey, u128)> {
    let mut merged: Vec<(ResourceKey, u128)> = Vec::new();
    for (key, amount) in items {
        if amount == 0 {
            continue;
        }
        match merged.iter_mut().find(|(other, _)| *other == key) {
            Some((_, total)) => *total += amount,
            None => merged.push((key, amount)),
        }
    }
    merged
}

// --- Pièces des serveurs de calcul -------------------------------------------------------------

/// Les processeurs (spec 13, « Calcul »).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Processor {
    Basic,
    Standard,
    Advanced,
    Pro,
    Server,
    Endgame,
}

impl Processor {
    pub const ALL: [Processor; 6] =
        [Processor::Basic, Processor::Standard, Processor::Advanced, Processor::Pro, Processor::Server, Processor::Endgame];

    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Les barrettes de RAM (spec 13) : 512 Mo, 2 Go, 8 Go, 32 Go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RamStick {
    Mb512,
    Gb2,
    Gb8,
    Gb32,
}

impl RamStick {
    pub const ALL: [RamStick; 4] = [RamStick::Mb512, RamStick::Gb2, RamStick::Gb8, RamStick::Gb32];

    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Une pièce d'un serveur de calcul.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Processor(Processor),
    Ram(RamStick),
}

/// Places d'un serveur de calcul : 2 processeurs, puis 4 barrettes de RAM (spec 6).
pub const COMPUTE_PROCESSORS: usize = 2;
pub const COMPUTE_RAM: usize = 4;
pub const COMPUTE_PARTS: usize = COMPUTE_PROCESSORS + COMPUTE_RAM;

/// La place `index` d'un serveur de calcul accepte-t-elle cette pièce ?
pub const fn part_fits(index: usize, part: Part) -> bool {
    match part {
        Part::Processor(_) => index < COMPUTE_PROCESSORS,
        Part::Ram(_) => index >= COMPUTE_PROCESSORS && index < COMPUTE_PARTS,
    }
}

// --- Calcul du plan ------------------------------------------------------------------------------

/// Une étape d'un plan : un programme et son nombre d'exécutions (d'essais, pour un craft à
/// probabilité).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub program: Program,
    pub executions: u128,
    /// Les objets de son produit que le plan attend d'elle.
    pub needed: u128,
}

/// Un plan réalisable (spec 7.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// L'objet demandé et sa quantité.
    pub target: (ResourceKey, u128),
    /// Ce qui sera pris dans le stock du réseau au lancement.
    pub from_stock: Vec<(ResourceKey, u128)>,
    /// Les étapes, chaque programme une fois, dans l'ordre où le calcul les a trouvées. À
    /// l'exécution, une étape attend que ses ingrédients soient là.
    pub steps: Vec<Step>,
    /// La RAM qu'il occupe, en Mo : chaque objet qui entre dans la commande, pris au stock ou
    /// fabriqué, compte 1 Mo.
    pub ram: u128,
}

/// Le résultat d'un calcul de plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanOutcome {
    Ready(Plan),
    /// Pas réalisable : ce qui manque, par objet, avec le programme le plus prioritaire à
    /// chaque étage.
    Missing(Vec<(ResourceKey, u128)>),
    /// Trop long : le calcul a dépassé son budget (spec 7.2, jamais de gel du serveur).
    TooLong,
}

/// Le budget d'un calcul de plan.
#[derive(Clone, Copy, Debug)]
pub struct PlanBudget {
    /// Demandes d'objets examinées, au plus.
    pub steps: usize,
    /// Heure limite, vérifiée de temps en temps.
    pub deadline: Option<Instant>,
}

impl Default for PlanBudget {
    fn default() -> Self {
        PlanBudget { steps: 200_000, deadline: None }
    }
}

/// Calcule le plan pour obtenir `amount` objets `key` (spec 7.2) : d'abord ce qui est en stock,
/// puis un programme pour le manque, le plus prioritaire d'abord, en sautant ceux dont les
/// ingrédients manquent ; récursivement, sans cycle.
///
/// `stock` donne ce que le réseau a de chaque objet qui peut servir ; un objet absent compte 0.
pub fn plan(key: ResourceKey, amount: u128, programs: &[Program], stock: &HashMap<ResourceKey, u128>, budget: PlanBudget) -> PlanOutcome {
    let mut by_output: HashMap<ResourceKey, Vec<usize>> = HashMap::new();
    for (index, program) in programs.iter().enumerate() {
        for &(output, _) in &program.outputs {
            let list = by_output.entry(output).or_default();
            if !list.contains(&index) {
                list.push(index);
            }
        }
    }
    // Le plus prioritaire d'abord ; à égalité, l'ordre des programmes.
    for list in by_output.values_mut() {
        list.sort_by_key(|&index| (std::cmp::Reverse(programs[index].priority), index));
    }
    let mut planner = Planner {
        programs,
        by_output,
        state: State { stock: stock.clone(), ..State::default() },
        stack: Vec::new(),
        budget,
        examined: 0,
        too_long: false,
    };
    if amount == 0 {
        return PlanOutcome::Ready(Plan { target: (key, 0), from_stock: Vec::new(), steps: Vec::new(), ram: 0 });
    }
    // On ne prend pas l'objet demandé dans le stock : on le fabrique.
    let strict = planner.make(key, amount, Mode::Strict);
    if planner.too_long {
        return PlanOutcome::TooLong;
    }
    if strict {
        return PlanOutcome::Ready(planner.finish(key, amount));
    }
    planner.state = State { stock: stock.clone(), ..State::default() };
    planner.make(key, amount, Mode::Report);
    if planner.too_long {
        return PlanOutcome::TooLong;
    }
    PlanOutcome::Missing(planner.state.missing.into_iter().collect())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Échoue au premier manque.
    Strict,
    /// Note les manques et continue, pour les montrer au joueur.
    Report,
}

/// L'état d'un calcul, copié avant chaque essai de programme pour revenir en arrière.
#[derive(Clone, Default)]
struct State {
    /// Ce qui reste dans le stock du réseau.
    stock: HashMap<ResourceKey, u128>,
    /// Ce que le plan produit en trop (sous-produits, exécutions arrondies), utilisable plus loin.
    spare: HashMap<ResourceKey, u128>,
    taken: BTreeMap<ResourceKey, u128>,
    /// (programme, exécutions, produits voulus), dans l'ordre où ils ont été trouvés.
    steps: Vec<(usize, u128, u128)>,
    missing: BTreeMap<ResourceKey, u128>,
}

struct Planner<'a> {
    programs: &'a [Program],
    by_output: HashMap<ResourceKey, Vec<usize>>,
    state: State,
    /// Les objets en cours de fabrication, pour refuser les cycles.
    stack: Vec<ResourceKey>,
    budget: PlanBudget,
    examined: usize,
    too_long: bool,
}

impl Planner<'_> {
    fn spend(&mut self) -> bool {
        self.examined += 1;
        if self.examined > self.budget.steps {
            self.too_long = true;
        } else if self.examined % 256 == 0 && self.budget.deadline.is_some_and(|deadline| Instant::now() > deadline) {
            self.too_long = true;
        }
        !self.too_long
    }

    /// Obtenir `amount` objets `key` pour un ingrédient : le surplus du plan, puis le stock,
    /// puis la fabrication.
    fn need(&mut self, key: ResourceKey, amount: u128, mode: Mode) -> bool {
        if !self.spend() {
            return false;
        }
        let mut left = amount;
        let spare = self.state.spare.entry(key).or_insert(0);
        let used = (*spare).min(left);
        *spare -= used;
        left -= used;
        let stock = self.state.stock.entry(key).or_insert(0);
        let taken = (*stock).min(left);
        *stock -= taken;
        left -= taken;
        if taken > 0 {
            *self.state.taken.entry(key).or_insert(0) += taken;
        }
        left == 0 || self.make(key, left, mode)
    }

    /// Fabriquer `amount` objets `key`.
    fn make(&mut self, key: ResourceKey, amount: u128, mode: Mode) -> bool {
        // Un programme qui demande un objet en cours de fabrication bouclerait : écarté.
        let looping = |index: &usize| {
            self.programs[*index].inputs().iter().any(|(input, _)| *input == key || self.stack.contains(input))
        };
        let candidates: Vec<usize> =
            self.by_output.get(&key).into_iter().flatten().copied().filter(|index| !looping(index)).collect();
        if self.stack.contains(&key) || candidates.is_empty() {
            return self.lack(key, amount, mode);
        }
        self.stack.push(key);
        let made = match mode {
            Mode::Strict => candidates.iter().any(|&index| {
                let before = self.state.clone();
                let ok = self.run(index, key, amount, Mode::Strict);
                if !ok && !self.too_long {
                    self.state = before;
                }
                ok
            }),
            // Les manques du programme le plus prioritaire.
            Mode::Report => self.run(candidates[0], key, amount, Mode::Report),
        };
        self.stack.pop();
        made
    }

    fn lack(&mut self, key: ResourceKey, amount: u128, mode: Mode) -> bool {
        if mode == Mode::Report {
            *self.state.missing.entry(key).or_insert(0) += amount;
        }
        false
    }

    /// Exécuter le programme `index` assez de fois pour `amount` objets `key`.
    fn run(&mut self, index: usize, key: ResourceKey, amount: u128, mode: Mode) -> bool {
        let program = &self.programs[index];
        let executions = program.tries_for(key, amount);
        let mut ok = true;
        for &(input, per) in program.inputs() {
            ok &= self.need(input, per * executions, mode);
            if (!ok && mode == Mode::Strict) || self.too_long {
                return false;
            }
        }
        // Ce qu'un craft à probabilité donne en trop n'est pas sûr : rien ne compte sur lui.
        if !program.uncertain() {
            for &(output, per) in program.outputs() {
                let produced = per * executions;
                let extra = if output == key { produced.saturating_sub(amount) } else { produced };
                if extra > 0 {
                    *self.state.spare.entry(output).or_insert(0) += extra;
                }
            }
        }
        match self.state.steps.iter_mut().find(|(other, ..)| *other == index) {
            Some((_, total, needed)) => {
                *total += executions;
                *needed += amount;
            }
            None => self.state.steps.push((index, executions, amount)),
        }
        ok
    }

    fn finish(self, key: ResourceKey, amount: u128) -> Plan {
        let from_stock: Vec<(ResourceKey, u128)> = self.state.taken.into_iter().collect();
        let steps: Vec<Step> = self
            .state
            .steps
            .into_iter()
            .map(|(index, executions, needed)| Step { program: self.programs[index].clone(), executions, needed })
            .collect();
        let produced: u128 = steps.iter().map(|step| step.executions * step.program.outputs().iter().map(|(_, n)| n).sum::<u128>()).sum();
        let ram = from_stock.iter().map(|(_, n)| n).sum::<u128>() + produced;
        Plan { target: (key, amount), from_stock, steps, ram }
    }
}
