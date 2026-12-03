//! Les commandes de l'autocraft dans le moteur (spec 7 et 8).
//!
//! Une commande vit dans un serveur de calcul : sa RAM garde les objets réservés au lancement,
//! les intermédiaires et les produits jusqu'à leur livraison au réseau. Les cœurs des
//! processeurs du réseau envoient des lots aux fabricateurs ; un lot emporte les ingrédients de
//! ses exécutions et revient avec leurs produits. Un fabricateur travaille comme une machine :
//! il prend sa bande passante entre lui et la baie de la commande, et sa vitesse se compte en
//! crafts par seconde.
//!
//! Comme pour les transferts, chaque déplacement retire et dépose la même quantité dans le même
//! appel : un objet est sur un support, dans une commande ou dans un lot, jamais nulle part. Seul
//! un craft transforme des objets, et le moteur en tient le compte ([`Engine::crafted`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use super::{Bandwidth, Engine, ExternalId, Externals, TickReport, TransferId};
use crate::balance::{KO_PER_MO, Machine, TICKS_PER_SECOND};
use crate::craft::{self, COMPUTE_PARTS, COMPUTE_PROCESSORS, Part, PlanBudget, PlanOutcome, Program, ProgramKind};
use crate::port::PortFilter;
use crate::medium::ServerKind;
use crate::resource::ResourceKey;
use crate::topology::{DeviceId, DeviceKind};
use crate::worker::{Compute, Job};

/// Clés USB d'un fabricateur ou d'un automate : autant de programmes.
pub const FABRICATOR_PROGRAMS: usize = 9;
/// Exécutions au plus dans un lot d'automate : une pile.
const MACHINE_LOT: u128 = 64;
/// Ticks sans nouveau résultat, ingrédients consommés, avant qu'un lot à probabilité soit fini.
const MACHINE_IDLE: u32 = 40;
/// Temps max d'un calcul de plan sur un worker (spec 7.2).
const PLAN_TIME: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlanId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OrderId(pub u64);

/// Où en est un calcul de plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanStatus {
    Computing,
    Done(PlanOutcome),
}

/// Pourquoi une commande ne part pas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchError {
    /// Pas de calcul sous cet identifiant.
    Unknown,
    /// Le plan n'est pas encore prêt.
    Computing,
    /// Le plan n'est pas réalisable : manques, ou calcul trop long.
    NotPossible,
    /// L'appareil qui a demandé le plan n'est plus relié à un réseau.
    NoNetwork,
    /// Aucun serveur de calcul du réseau n'a assez de RAM libre.
    NoRam,
    /// Des ingrédients ont quitté le stock depuis le calcul : le plan est recalculé (spec 8).
    StockChanged,
}

/// L'étape d'une commande.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderState {
    /// Ses lots partent et reviennent.
    Running,
    /// Tout est fait : ce qu'elle garde part dans le stock du réseau.
    Delivering,
    /// Annulée : ce qu'elle garde retourne au stock du réseau.
    Cancelled,
}

/// Pourquoi une commande n'avance plus (spec 7.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stall {
    /// Pas de fabricateur alimenté dans le réseau.
    NoFabricator,
    /// Pas de processeur dans les serveurs de calcul du réseau.
    NoProcessor,
    /// Sa baie est en pause faute d'énergie, ou hors réseau.
    Unpowered,
    /// Sa baie est en pause : elle a atteint 90 °C (spec 3.2).
    Overheated,
    /// Le stockage du réseau est plein : ce qu'elle livre attend dans sa RAM.
    NoRoom,
    /// Ses lots attendent leurs ingrédients, ou des machines occupées.
    Waiting,
    /// Pas d'automate alimenté avec la clé d'un de ses programmes de traitement.
    NoAutomate,
    /// Un craft à probabilité a fait tous ses essais sans obtenir assez (spec 7.3).
    Unlucky,
}

/// Une étape du plan, dans une commande.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderStep {
    pub program: Program,
    /// Exécutions pas encore envoyées.
    pub waiting: u128,
    /// Exécutions parties dans des lots.
    pub running: u128,
    /// Les objets de son produit que la commande attend d'elle.
    pub needed: u128,
    /// Pour un craft à probabilité : les produits obtenus, les essais envoyés et prévus.
    pub made: u128,
    pub tries: u128,
    pub planned: u128,
    /// Essais accordés en plus par le joueur après une malchance (« continuer »).
    pub extra: u128,
}

impl OrderStep {
    pub fn new(program: Program, executions: u128, needed: u128) -> OrderStep {
        OrderStep { program, waiting: executions, running: 0, needed, made: 0, tries: 0, planned: executions, extra: 0 }
    }

    /// Finie : tout est revenu, et pour un craft à probabilité, assez de produits sont là.
    fn done(&self) -> bool {
        self.waiting == 0 && self.running == 0 && (!self.program.uncertain() || self.made >= self.needed)
    }

    /// Un craft à probabilité qui a fait tous ses essais sans obtenir assez.
    fn unlucky(&self) -> bool {
        self.program.uncertain() && !self.done() && self.waiting == 0 && self.running == 0 && self.tries >= self.max_tries()
    }

    fn max_tries(&self) -> u128 {
        self.planned.max(1) * u128::from(self.program.max_tries()) + self.extra
    }
}

/// Une commande en cours (spec 8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    target: (ResourceKey, u128),
    rack: DeviceId,
    server: usize,
    ram: u128,
    held: BTreeMap<ResourceKey, u128>,
    steps: Vec<OrderStep>,
    state: OrderState,
    stall: Option<Stall>,
    /// Le dernier tick où elle a avancé.
    progress: u64,
    /// Le prochain essai de livraison.
    retry: u64,
}

impl Order {
    /// L'objet demandé et sa quantité.
    pub fn target(&self) -> (ResourceKey, u128) {
        self.target
    }

    /// La baie et l'emplacement du serveur de calcul qui la tient.
    pub fn server(&self) -> (DeviceId, usize) {
        (self.rack, self.server)
    }

    /// La RAM qu'elle occupe, en Mo.
    pub fn ram(&self) -> u128 {
        self.ram
    }

    pub fn state(&self) -> OrderState {
        self.state
    }

    /// Pourquoi elle n'avance plus, si elle est bloquée.
    pub fn stall(&self) -> Option<Stall> {
        self.stall
    }

    /// Ce que sa RAM garde, hors lots partis.
    pub fn held(&self) -> impl Iterator<Item = (ResourceKey, u128)> + '_ {
        self.held.iter().map(|(&key, &amount)| (key, amount))
    }

    pub fn steps(&self) -> &[OrderStep] {
        &self.steps
    }

    /// Les exécutions qui restent à faire, envoyées ou non.
    pub fn remaining(&self) -> u128 {
        self.steps.iter().map(|step| step.waiting + step.running).sum()
    }

    fn finished(&self) -> bool {
        self.steps.iter().all(OrderStep::done)
    }
}

/// Un cœur de processeur : baie, serveur, place du processeur, numéro du cœur.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct CoreRef {
    rack: DeviceId,
    server: usize,
    place: usize,
    core: u32,
}

/// Ce qu'un lot d'automate attend de sa machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MachineLot {
    /// Les résultats encore attendus (un craft certain).
    pub expected: BTreeMap<ResourceKey, u128>,
    /// Ticks sans résultat depuis que les ingrédients sont consommés (craft à probabilité).
    pub idle: u32,
}

/// Un lot parti vers un fabricateur, ou vers la machine d'un automate.
#[derive(Clone, Debug)]
pub(crate) struct Lot {
    order: OrderId,
    step: usize,
    pub(super) machine: DeviceId,
    pub(super) rack: DeviceId,
    /// Le cœur qui le mène ; aucun pour un lot d'automate relu d'une sauvegarde.
    core: Option<CoreRef>,
    /// Un lot d'automate : ses ingrédients sont dans la machine, pas dans le lot.
    on_machine: Option<MachineLot>,
    /// Exécutions du lot, et celles qui restent à faire.
    size: u128,
    left: u128,
    /// Les ingrédients des exécutions qui restent.
    inputs: BTreeMap<ResourceKey, u128>,
    /// Les produits des exécutions faites.
    outputs: BTreeMap<ResourceKey, u128>,
    spec: Machine,
    credit: u64,
    pub(super) bandwidth: Option<Bandwidth>,
    /// Compté dans l'activité de sa machine et de sa baie (voir `Engine::track`).
    pub(super) working: bool,
}

impl Lot {
    pub(super) fn demand(&self) -> u64 {
        self.spec.bandwidth.max(1) * KO_PER_MO
    }

    pub(super) fn speed(&self) -> u64 {
        self.spec.speed
    }
}

#[derive(Debug)]
struct PlanRequest {
    device: DeviceId,
    key: ResourceKey,
    amount: u128,
    status: PlanStatus,
    job: Option<Job<PlanOutcome>>,
    /// Le plan compte aussi le stock vu par satellite : seul un lancement par
    /// [`Engine::launch_with`] peut le prendre.
    remote: bool,
}

/// Le stock d'un réseau d'une autre dimension, relié par satellite (spec 11.1), pour lancer
/// une commande qui s'en sert. La couche de jeu le tient, avec les deux moteurs à la fois.
pub trait RemoteStock {
    /// Ce qu'on peut prendre de cet objet, exactement, maintenant.
    fn available(&self, key: ResourceKey) -> u128;
    /// Prend jusqu'à `amount` objets ; renvoie ce qui est venu.
    fn take(&mut self, key: ResourceKey, amount: u128) -> u128;
}

/// Aucun réseau relié par satellite.
pub struct NoRemote;

impl RemoteStock for NoRemote {
    fn available(&self, _: ResourceKey) -> u128 {
        0
    }

    fn take(&mut self, _: ResourceKey, _: u128) -> u128 {
        0
    }
}

/// Ce que les crafts ont consommé et produit, par objet, depuis la création du moteur.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Crafted {
    pub consumed: u128,
    pub produced: u128,
}

/// L'état de l'autocraft dans le moteur.
#[derive(Debug, Default)]
pub(crate) struct Crafting {
    pub(super) orders: BTreeMap<OrderId, Order>,
    pub(super) next_order: u64,
    plans: BTreeMap<PlanId, PlanRequest>,
    next_plan: u64,
    pub(super) lots: BTreeMap<TransferId, Lot>,
    /// Les fabricateurs, qui gardent les programmes et exécutent les lots.
    pub(super) fabricators: BTreeSet<DeviceId>,
    /// Les automates, qui gardent les programmes de traitement et servent leur machine.
    pub(super) automates: BTreeSet<DeviceId>,
    /// Les baies qui ont au moins un serveur de calcul.
    pub(super) computes: BTreeSet<DeviceId>,
    /// Le tick où chaque cœur peut envoyer son prochain lot.
    cores_next: HashMap<CoreRef, u64>,
    busy_cores: HashSet<CoreRef>,
    ledger: BTreeMap<ResourceKey, Crafted>,
}

impl Crafting {
    /// Les numéros de plan et de commande commencent à 1.
    pub(super) fn new() -> Crafting {
        Crafting { next_order: 1, next_plan: 1, ..Crafting::default() }
    }
}

/// Les machines et les cœurs libres d'un réseau, ce tick.
struct Free {
    machines: VecDeque<DeviceId>,
    automates: Vec<DeviceId>,
    cores: Vec<CoreRef>,
}

/// La machine voisine d'un automate, telle que la couche de jeu la nomme, et son réglage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutomateConfig {
    /// Le côté où est sa machine.
    pub face: crate::port::Side,
    /// Où il pousse les ingrédients : la face de la machine qui le touche.
    pub push: Option<ExternalId>,
    /// D'où il reprend les résultats : toutes les faces de la machine.
    pub pull: Option<ExternalId>,
    /// Où il pousse un ingrédient qui a sa face : chaque face de la machine, dans l'ordre de
    /// [`Side::ALL`](crate::port::Side::ALL).
    pub faces: [Option<ExternalId>; 6],
    /// N'envoyer un lot que quand la machine est vide (spec 7.5).
    pub wait_empty: bool,
}

impl Engine {
    // --- Programmes et pièces ----------------------------------------------------------------

    /// Met une clé USB (son programme) dans l'emplacement `index` d'un fabricateur (recette
    /// d'établi) ou d'un automate (traitement). La rend si l'emplacement est pris ou absent, ou si
    /// le programme n'est pas de la bonne sorte.
    pub fn insert_program(&mut self, id: DeviceId, index: usize, program: Program) -> Result<(), Program> {
        let fits = match self.devices.get(&id).map(|device| device.kind) {
            Some(DeviceKind::Fabricator(_)) => program.kind() == ProgramKind::Craft,
            Some(DeviceKind::Automate) => program.kind() == ProgramKind::Processing,
            _ => false,
        };
        if !fits {
            return Err(program);
        }
        match self.devices.get_mut(&id).and_then(|device| device.programs.get_mut(index)) {
            Some(slot @ None) => {
                *slot = Some(program);
                Ok(())
            }
            _ => Err(program),
        }
    }

    /// Retire la clé USB de l'emplacement `index` d'un fabricateur. Les commandes en cours
    /// gardent leur copie du programme.
    pub fn take_program(&mut self, id: DeviceId, index: usize) -> Option<Program> {
        self.devices.get_mut(&id)?.programs.get_mut(index)?.take()
    }

    /// Glisse un serveur de calcul dans l'emplacement `index` d'une baie, avec ses pièces à leur
    /// place. Le rend s'il ne peut pas y aller.
    pub fn insert_compute_server(&mut self, id: DeviceId, index: usize, parts: Vec<Option<Part>>) -> Result<(), Vec<Option<Part>>> {
        let fits = parts.len() <= COMPUTE_PARTS
            && parts.iter().enumerate().all(|(place, part)| part.is_none_or(|part| craft::part_fits(place, part)));
        if !fits || self.insert_server(id, index, ServerKind::Compute, Vec::new()).is_err() {
            return Err(parts);
        }
        let device = self.devices.get_mut(&id).expect("serveur posé à l'instant");
        for (place, part) in parts.into_iter().enumerate() {
            device.parts[index * COMPUTE_PARTS + place] = part;
        }
        self.craft.computes.insert(id);
        Ok(())
    }

    /// Met une pièce à la place `place` du serveur de calcul `server` d'une baie. La rend si la
    /// place est prise, n'existe pas, ou ne prend pas ce genre de pièce.
    pub fn insert_part(&mut self, id: DeviceId, server: usize, place: usize, part: Part) -> Result<(), Part> {
        let Some(device) = self.devices.get_mut(&id) else { return Err(part) };
        if device.servers.get(server).copied().flatten() != Some(ServerKind::Compute) || !craft::part_fits(place, part) {
            return Err(part);
        }
        match device.parts.get_mut(server * COMPUTE_PARTS + place) {
            Some(slot @ None) => {
                *slot = Some(part);
                Ok(())
            }
            _ => Err(part),
        }
    }

    /// Retire une pièce d'un serveur de calcul. Une barrette dont la RAM sert à des commandes
    /// reste en place.
    pub fn take_part(&mut self, id: DeviceId, server: usize, place: usize) -> Option<Part> {
        let index = server * COMPUTE_PARTS + place;
        let part = (*self.devices.get(&id)?.parts.get(index)?)?;
        if let Part::Ram(stick) = part
            && self.ram_capacity(id, server) - self.balance.ram(stick) < self.ram_used(id, server)
        {
            return None;
        }
        self.devices.get_mut(&id)?.parts[index].take()
    }

    /// Les pièces d'un serveur de calcul, à leur place.
    pub fn compute_parts(&self, id: DeviceId, server: usize) -> Option<&[Option<Part>]> {
        let device = self.devices.get(&id)?;
        (device.servers.get(server).copied().flatten() == Some(ServerKind::Compute))
            .then(|| &device.parts[server * COMPUTE_PARTS..(server + 1) * COMPUTE_PARTS])
    }

    /// La RAM d'un serveur de calcul, en Mo.
    pub fn ram_capacity(&self, id: DeviceId, server: usize) -> u128 {
        self.compute_parts(id, server)
            .into_iter()
            .flatten()
            .flatten()
            .map(|part| match part {
                Part::Ram(stick) => self.balance.ram(*stick),
                Part::Processor(_) => 0,
            })
            .sum()
    }

    /// La RAM qu'occupent les commandes d'un serveur de calcul, en Mo.
    pub fn ram_used(&self, id: DeviceId, server: usize) -> u128 {
        self.craft.orders.values().filter(|order| order.rack == id && order.server == server).map(|order| order.ram).sum()
    }

    /// Les programmes que le réseau de cet appareil connaît : ceux des clés de ses fabricateurs.
    pub fn network_programs(&mut self, id: DeviceId) -> Vec<Program> {
        self.refresh_for_reading();
        self.topology.network_index(id).map(|network| self.programs_of(network)).unwrap_or_default()
    }

    /// Ce que le réseau de cet appareil sait fabriquer : le produit de chacun de ses programmes,
    /// sans doublon, dans l'ordre des clés.
    pub fn network_products(&mut self, id: DeviceId) -> Vec<ResourceKey> {
        let mut products: Vec<ResourceKey> = self.network_programs(id).iter().map(|program| program.product().0).collect();
        products.sort_unstable();
        products.dedup();
        products
    }

    /// Une commande de cet objet tourne-t-elle dans le réseau de cet appareil ?
    pub(crate) fn order_running(&self, id: DeviceId, key: ResourceKey) -> bool {
        let Some(network) = self.topology.network_index(id) else { return false };
        self.craft.orders.values().any(|order| {
            order.target.0 == key && order.state == OrderState::Running && self.topology.network_index(order.rack) == Some(network)
        })
    }

    /// Les commandes du réseau de cet appareil : celles dont la baie y est.
    pub fn network_orders(&mut self, id: DeviceId) -> Vec<OrderId> {
        self.refresh_for_reading();
        let Some(network) = self.topology.network_index(id) else { return Vec::new() };
        self.craft
            .orders
            .iter()
            .filter(|(_, order)| self.topology.network_index(order.rack) == Some(network))
            .map(|(&order, _)| order)
            .collect()
    }

    /// La machine d'un automate : où il pousse, d'où il reprend. `None` quand il n'y a rien
    /// devant lui.
    pub fn set_automate_targets(&mut self, id: DeviceId, push: Option<ExternalId>, pull: Option<ExternalId>) {
        if let Some(config) = self.devices.get_mut(&id).and_then(|device| device.automate.as_mut()) {
            config.push = push;
            config.pull = pull;
        }
    }

    /// Les six faces de la machine d'un automate, par où entrent les ingrédients qui ont la leur.
    pub fn set_automate_faces(&mut self, id: DeviceId, faces: [Option<ExternalId>; 6]) {
        if let Some(config) = self.devices.get_mut(&id).and_then(|device| device.automate.as_mut()) {
            config.faces = faces;
        }
    }

    /// Le mode « attendre que la machine soit vide » d'un automate.
    pub fn set_automate_wait(&mut self, id: DeviceId, wait_empty: bool) {
        if let Some(config) = self.devices.get_mut(&id).and_then(|device| device.automate.as_mut()) {
            config.wait_empty = wait_empty;
        }
    }

    /// Les programmes des machines du réseau, et de celles que lui prêtent ses amis.
    fn programs_of(&self, network: usize) -> Vec<Program> {
        let mut programs: Vec<Program> = Vec::new();
        let shared = self.shared_machines(network);
        for id in self.craft.fabricators.iter().chain(&self.craft.automates) {
            if self.topology.network_index(*id) != Some(network) && !shared.contains(id) {
                continue;
            }
            for program in self.devices.get(id).into_iter().flat_map(|device| device.programs.iter().flatten()) {
                if !programs.contains(program) {
                    programs.push(program.clone());
                }
            }
        }
        programs
    }

    // --- Plans et lancement ------------------------------------------------------------------

    /// Demande le plan pour fabriquer `amount` objets `key` avec le réseau de l'appareil `id`
    /// (un PC). Le calcul part sur un worker en mode [`Compute::Threads`] ; en mode inline, il
    /// est fait tout de suite. `None` si l'appareil n'est pas relié à un réseau.
    pub fn request_plan(&mut self, id: DeviceId, key: ResourceKey, amount: u128) -> Option<PlanId> {
        self.plan_request(id, key, amount, false)
    }

    /// Comme [`request_plan`](Self::request_plan), en comptant aussi ce que le réseau voit par
    /// satellite dans une autre dimension (spec 11.1). Le plan se lance par
    /// [`launch_with`](Self::launch_with), qui prend ce stock de l'autre côté.
    pub fn request_plan_remote(&mut self, id: DeviceId, key: ResourceKey, amount: u128) -> Option<PlanId> {
        self.plan_request(id, key, amount, true)
    }

    fn plan_request(&mut self, id: DeviceId, key: ResourceKey, amount: u128, remote: bool) -> Option<PlanId> {
        self.refresh_for_reading();
        self.topology.network_index(id)?;
        let plan = PlanId(self.craft.next_plan);
        self.craft.next_plan += 1;
        let request = PlanRequest { device: id, key, amount, status: PlanStatus::Computing, job: None, remote };
        self.craft.plans.insert(plan, request);
        self.start_plan(plan, self.compute == Compute::Inline);
        Some(plan)
    }

    /// Comme [`request_plan`](Self::request_plan), mais calculé tout de suite, même en mode
    /// threads (commandes de débogage).
    pub fn plan_now(&mut self, id: DeviceId, key: ResourceKey, amount: u128) -> Option<PlanId> {
        self.refresh_for_reading();
        self.topology.network_index(id)?;
        let plan = PlanId(self.craft.next_plan);
        self.craft.next_plan += 1;
        let request = PlanRequest { device: id, key, amount, status: PlanStatus::Computing, job: None, remote: false };
        self.craft.plans.insert(plan, request);
        self.start_plan(plan, true);
        Some(plan)
    }

    /// (Re)lance le calcul d'un plan sur l'état actuel du réseau, ici ou sur un worker.
    fn start_plan(&mut self, plan: PlanId, inline: bool) {
        let Some(request) = self.craft.plans.get(&plan) else { return };
        let (device, key, amount, remote) = (request.device, request.key, request.amount, request.remote);
        let Some(network) = self.topology.network_index(device) else {
            let request = self.craft.plans.get_mut(&plan).expect("vérifié");
            request.status = PlanStatus::Done(PlanOutcome::Missing(vec![(key, amount)]));
            return;
        };
        let programs = self.programs_of(network);
        let stock = self.plan_stock(network, key, &programs, remote);
        let request = self.craft.plans.get_mut(&plan).expect("vérifié");
        request.status = PlanStatus::Computing;
        if inline {
            request.status = PlanStatus::Done(craft::plan(key, amount, &programs, &stock, PlanBudget::default()));
            request.job = None;
        } else {
            request.job = Some(Job::spawn(move || {
                let budget = PlanBudget { deadline: Some(Instant::now() + PLAN_TIME), ..PlanBudget::default() };
                craft::plan(key, amount, &programs, &stock, budget)
            }));
        }
    }

    /// Le stock du réseau pour chaque objet qui peut servir à fabriquer `key` : un parcours des
    /// programmes depuis `key`, sans lire le reste du stock.
    fn plan_stock(&self, network: usize, key: ResourceKey, programs: &[Program], remote: bool) -> HashMap<ResourceKey, u128> {
        let mut stock = HashMap::new();
        let mut queue = vec![key];
        let mut seen = HashSet::from([key]);
        while let Some(wanted) = queue.pop() {
            let far = if remote { self.remote_amount(network, wanted) } else { 0 };
            stock.insert(wanted, self.available_in(network, wanted) + far);
            for program in programs.iter().filter(|program| program.yields(wanted) > 0) {
                for &(input, _) in program.inputs() {
                    if seen.insert(input) {
                        queue.push(input);
                    }
                }
            }
        }
        stock
    }

    /// Ce que le réseau voit de cet objet dans une autre dimension, par satellite.
    fn remote_amount(&self, network: usize, key: ResourceKey) -> u128 {
        let Some(id) = self.id_of(network) else { return 0 };
        self.remote_views.get(&id).and_then(|view| view.get(&key).copied()).unwrap_or(0)
    }

    /// Ce que le réseau peut sortir de cet objet maintenant : sur ses supports alimentés, et
    /// chez les amis qui le partagent.
    pub(super) fn available_in(&self, network: usize, key: ResourceKey) -> u128 {
        self.amount_own(network, key) + self.shared_amount(network, key)
    }

    pub fn plan_status(&self, plan: PlanId) -> Option<&PlanStatus> {
        self.craft.plans.get(&plan).map(|request| &request.status)
    }

    /// Oublie un plan qu'on ne lancera pas.
    pub fn forget_plan(&mut self, plan: PlanId) {
        self.craft.plans.remove(&plan);
    }

    /// Applique les plans calculés sur des workers.
    fn run_plans(&mut self) {
        for request in self.craft.plans.values_mut() {
            if request.job.as_ref().is_some_and(Job::is_ready) {
                request.status = PlanStatus::Done(request.job.take().expect("vérifié").wait());
            }
        }
    }

    /// Attend la fin des calculs de plan en cours (tests).
    pub fn wait_for_plans(&mut self) {
        for request in self.craft.plans.values_mut() {
            if let Some(job) = request.job.take() {
                request.status = PlanStatus::Done(job.wait());
            }
        }
    }

    /// Lance la commande d'un plan prêt (spec 8) : réserve d'un coup ses ingrédients dans la
    /// RAM d'un serveur de calcul. Si des ingrédients manquent depuis le calcul, le plan est
    /// recalculé et rien ne bouge.
    pub fn launch(&mut self, plan: PlanId) -> Result<OrderId, LaunchError> {
        self.launch_with(plan, &mut NoRemote)
    }

    /// Comme [`launch`](Self::launch), et ce qui manque se prend dans `remote` : le stock d'un
    /// réseau d'une autre dimension, relié par satellite. Tout est vérifié avant de prendre quoi
    /// que ce soit.
    pub fn launch_with(&mut self, plan: PlanId, remote: &mut dyn RemoteStock) -> Result<OrderId, LaunchError> {
        self.refresh_for_reading();
        let request = self.craft.plans.get(&plan).ok_or(LaunchError::Unknown)?;
        let ready = match &request.status {
            PlanStatus::Computing => return Err(LaunchError::Computing),
            PlanStatus::Done(PlanOutcome::Ready(ready)) => ready.clone(),
            PlanStatus::Done(_) => return Err(LaunchError::NotPossible),
        };
        let network = self.topology.network_index(request.device).ok_or(LaunchError::NoNetwork)?;
        if ready.from_stock.iter().any(|&(key, amount)| self.available_in(network, key) + remote.available(key) < amount) {
            self.start_plan(plan, self.compute == Compute::Inline);
            return Err(LaunchError::StockChanged);
        }
        let (rack, server) = self.free_compute(network, ready.ram).ok_or(LaunchError::NoRam)?;
        let mut held = BTreeMap::new();
        for &(key, amount) in &ready.from_stock {
            let mut taken = self.extract_from(network, key, amount);
            if taken < amount {
                taken += remote.take(key, amount - taken);
            }
            debug_assert_eq!(taken, amount, "vérifié juste avant, dans le même appel");
            *held.entry(key).or_insert(0) += taken;
        }
        self.craft.plans.remove(&plan);
        let id = OrderId(self.craft.next_order);
        self.craft.next_order += 1;
        let steps = ready.steps.into_iter().map(|step| OrderStep::new(step.program, step.executions, step.needed)).collect();
        let order = Order {
            target: ready.target,
            rack,
            server,
            ram: ready.ram,
            held,
            steps,
            state: OrderState::Running,
            stall: None,
            progress: self.ticks,
            retry: 0,
        };
        self.craft.orders.insert(id, order);
        Ok(id)
    }

    /// Le premier serveur de calcul du réseau qui a `ram` Mo libres.
    fn free_compute(&self, network: usize, ram: u128) -> Option<(DeviceId, usize)> {
        self.craft
            .computes
            .iter()
            .filter(|id| self.topology.network_index(**id) == Some(network))
            .flat_map(|&id| {
                let servers = self.devices.get(&id).map_or(0, |device| device.servers.len());
                (0..servers).map(move |server| (id, server))
            })
            .find(|&(id, server)| {
                self.compute_parts(id, server).is_some() && self.ram_capacity(id, server) - self.ram_used(id, server) >= ram
            })
    }

    /// Sort jusqu'à `max` objets `key` du réseau, selon les règles de sortie (spec 5.2).
    /// Chez soi d'abord, puis chez les amis qui le partagent.
    fn extract_from(&mut self, network: usize, key: ResourceKey, max: u128) -> u128 {
        let own = self.extract_own(network, key, max);
        if own < max { own + self.take_shared(network, key, max - own) } else { own }
    }

    // --- Commandes en cours ------------------------------------------------------------------

    pub fn order(&self, id: OrderId) -> Option<&Order> {
        self.craft.orders.get(&id)
    }

    pub fn orders(&self) -> impl Iterator<Item = (OrderId, &Order)> {
        self.craft.orders.iter().map(|(&id, order)| (id, order))
    }

    /// Le lot d'un fabricateur : les crafts qui lui restent, et s'il travaille (alimenté et
    /// relié à la baie de sa commande).
    pub fn fabricator_lot(&self, id: DeviceId) -> Option<(u128, bool)> {
        let lot = self.craft.lots.get(&self.devices.get(&id)?.lot?)?;
        Some((lot.left, lot.working))
    }

    /// Ce que les crafts ont consommé et produit, par objet.
    pub fn crafted(&self) -> &BTreeMap<ResourceKey, Crafted> {
        &self.craft.ledger
    }

    /// Tous les objets que tiennent les commandes : leur RAM et leurs lots partis.
    pub fn order_items(&self) -> BTreeMap<ResourceKey, u128> {
        let mut items = BTreeMap::new();
        for order in self.craft.orders.values() {
            for (&key, &amount) in &order.held {
                *items.entry(key).or_insert(0) += amount;
            }
        }
        for lot in self.craft.lots.values() {
            // Les ingrédients d'un lot d'automate sont dans sa machine.
            let inputs = lot.inputs.iter().filter(|_| lot.on_machine.is_none());
            for (&key, &amount) in inputs.chain(&lot.outputs) {
                *items.entry(key).or_insert(0) += amount;
            }
        }
        items
    }

    /// Annule une commande (spec 7.6) : ses lots reviennent tout de suite (un fabricateur rend
    /// ses ingrédients et ce qu'il a déjà fait), puis tout ce qu'elle garde retourne au stock.
    pub fn cancel_order(&mut self, id: OrderId) -> bool {
        if !self.craft.orders.contains_key(&id) {
            return false;
        }
        // Un lot d'automate reste dehors : ses résultats rentrent à leur retour.
        let lots: Vec<TransferId> = self
            .craft
            .lots
            .iter()
            .filter(|(_, lot)| lot.order == id && lot.on_machine.is_none())
            .map(|(&lot, _)| lot)
            .collect();
        for lot in lots {
            self.recall_lot(lot);
        }
        let order = self.craft.orders.get_mut(&id).expect("vérifié");
        for step in &mut order.steps {
            step.waiting = 0;
        }
        order.state = OrderState::Cancelled;
        order.stall = None;
        order.retry = 0;
        true
    }

    /// « Continuer » après une malchance (spec 7.3) : chaque craft à probabilité de la commande
    /// qui a fait tous ses essais en reçoit autant que prévu au départ. Faux si rien n'était
    /// bloqué par la malchance.
    pub fn continue_order(&mut self, id: OrderId) -> bool {
        let Some(order) = self.craft.orders.get_mut(&id) else { return false };
        let mut unblocked = false;
        for step in order.steps.iter_mut().filter(|step| step.unlucky()) {
            step.extra += step.planned.max(1);
            unblocked = true;
        }
        if unblocked {
            order.stall = None;
            order.progress = self.ticks;
        }
        unblocked
    }

    /// Fait revenir un lot avant la fin : ses ingrédients et ses produits retournent dans la
    /// RAM de sa commande, et ses exécutions pas faites redeviennent à envoyer.
    fn recall_lot(&mut self, id: TransferId) {
        let Some(lot) = self.craft.lots.remove(&id) else { return };
        self.release_lot(id, &lot);
        let Some(order) = self.craft.orders.get_mut(&lot.order) else { return };
        for (key, amount) in lot.inputs.into_iter().chain(lot.outputs) {
            *order.held.entry(key).or_insert(0) += amount;
        }
        let step = &mut order.steps[lot.step];
        step.running -= lot.size;
        step.waiting += lot.left;
    }

    /// Libère la machine et le cœur d'un lot qui s'arrête, et son activité.
    fn release_lot(&mut self, id: TransferId, lot: &Lot) {
        if let Some(device) = self.devices.get_mut(&lot.machine)
            && device.lot == Some(id)
        {
            device.lot = None;
        }
        if let Some(core) = lot.core {
            self.craft.busy_cores.remove(&core);
        }
        if lot.working {
            self.track(lot.machine, false);
            self.track(lot.rack, false);
            self.flow_dirty = true;
        }
    }

    /// Un fabricateur cassé : ses lots reviennent à leur commande, qui les renverra ailleurs.
    /// Son activité a déjà été retirée avec lui. Un automate cassé abandonne ses lots : leurs
    /// ingrédients restent dans la machine (le joueur les y reprend), leurs résultats déjà repris
    /// reviennent à la commande, qui attend alors des ingrédients qui ne viendront plus.
    pub(super) fn machine_removed(&mut self, id: DeviceId) {
        let lots: Vec<TransferId> = self.craft.lots.iter().filter(|(_, lot)| lot.machine == id).map(|(&lot, _)| lot).collect();
        self.craft.automates.remove(&id);
        for lot in lots {
            if self.craft.lots.get(&lot).is_some_and(|lot| lot.on_machine.is_some()) {
                self.finish_machine_lot(lot);
                continue;
            }
            if let Some(lot) = self.craft.lots.get_mut(&lot)
                && lot.working
            {
                // La machine n'est plus là : seule la baie perd ce lot.
                lot.working = false;
                let rack = lot.rack;
                self.track(rack, false);
                self.flow_dirty = true;
            }
            self.recall_lot(lot);
        }
        self.craft.fabricators.remove(&id);
    }

    /// Une baie cassée : ses commandes sont annulées, et ce qu'elles gardaient retourne au
    /// réseau `network`, celui où elle était. Renvoie ce qui n'y a pas trouvé de place.
    pub(super) fn rack_removed(&mut self, id: DeviceId, network: Option<usize>) -> Vec<(ResourceKey, u128)> {
        self.craft.computes.remove(&id);
        let orders: Vec<OrderId> = self.craft.orders.iter().filter(|(_, order)| order.rack == id).map(|(&order, _)| order).collect();
        let mut loose: BTreeMap<ResourceKey, u128> = BTreeMap::new();
        for order in orders {
            let lots: Vec<TransferId> =
                self.craft.lots.iter().filter(|(_, lot)| lot.order == order).map(|(&lot, _)| lot).collect();
            for lot in lots {
                if self.craft.lots.get(&lot).is_some_and(|lot| lot.on_machine.is_some()) {
                    self.finish_machine_lot(lot);
                    continue;
                }
                if let Some(lot) = self.craft.lots.get_mut(&lot)
                    && lot.working
                {
                    // La baie n'est plus là : seule la machine perd ce lot.
                    lot.working = false;
                    let machine = lot.machine;
                    self.track(machine, false);
                    self.flow_dirty = true;
                }
                self.recall_lot(lot);
            }
            let held = self.craft.orders.remove(&order).map(|order| order.held).unwrap_or_default();
            for (key, amount) in held {
                let stored = network.map_or(0, |network| self.store(network, key, amount));
                if amount > stored {
                    *loose.entry(key).or_insert(0) += amount - stored;
                }
            }
        }
        loose.into_iter().collect()
    }

    /// Un serveur de calcul qui tient des commandes ne sort pas de sa baie.
    pub(super) fn server_has_orders(&self, id: DeviceId, server: usize) -> bool {
        self.craft.orders.values().any(|order| order.rack == id && order.server == server)
    }

    /// Chaque tick : plans calculés, lots à envoyer, livraisons, commandes bloquées.
    pub(super) fn run_orders(&mut self, externals: &mut dyn Externals, report: &mut TickReport) {
        self.run_plans();
        if self.craft.orders.is_empty() {
            return;
        }
        let now = self.ticks;
        let stall_after = self.balance.order_stall_seconds * TICKS_PER_SECOND;
        let mut free: HashMap<usize, Free> = HashMap::new();
        let ids: Vec<OrderId> = self.craft.orders.keys().copied().collect();
        for id in ids {
            let order = &self.craft.orders[&id];
            let network = self.topology.network_index(order.rack);
            if order.state == OrderState::Running && order.finished() {
                self.craft.orders.get_mut(&id).expect("listée").state = OrderState::Delivering;
            }
            let order = &self.craft.orders[&id];
            if order.state != OrderState::Running {
                if order.retry <= now {
                    report.orders_changed = true;
                    if self.deliver(id, network) {
                        self.craft.orders.remove(&id);
                        report.orders_done.push(id);
                    }
                }
                continue;
            }
            if let Some(network) = network {
                report.orders_changed |= self.retry_unlucky(id, network);
                report.orders_changed |= self.dispatch(id, network, &mut free, externals);
            }
            let order = &self.craft.orders[&id];
            // La malchance se montre tout de suite : elle attend le joueur (spec 7.3).
            let unlucky = order.steps.iter().any(OrderStep::unlucky);
            let stalled = unlucky || now.saturating_sub(order.progress) >= stall_after;
            let stall = stalled.then(|| self.stall_cause(id, network));
            self.craft.orders.get_mut(&id).expect("listée").stall = stall;
        }
    }

    /// Range dans le stock ce qu'une commande finie ou annulée garde. Vrai quand tout est rangé
    /// et qu'aucun de ses lots n'est encore dehors : la commande est finie.
    fn deliver(&mut self, id: OrderId, network: Option<usize>) -> bool {
        let now = self.ticks;
        let held: Vec<(ResourceKey, u128)> = self.craft.orders[&id].held.iter().map(|(&key, &amount)| (key, amount)).collect();
        let mut stored_any = false;
        let mut left: BTreeMap<ResourceKey, u128> = BTreeMap::new();
        for (key, amount) in held {
            let stored = network.map_or(0, |network| self.store(network, key, amount));
            stored_any |= stored > 0;
            if amount > stored {
                left.insert(key, amount - stored);
            }
        }
        let lots_out = self.craft.lots.values().any(|lot| lot.order == id);
        let order = self.craft.orders.get_mut(&id).expect("listée");
        order.held = left;
        if stored_any {
            order.progress = now;
        }
        if order.held.is_empty() && !lots_out {
            return true;
        }
        // Plus de place : on réessaie dans une seconde.
        order.retry = now + TICKS_PER_SECOND;
        order.stall = (!order.held.is_empty()).then_some(Stall::NoRoom);
        false
    }

    fn stall_cause(&self, id: OrderId, network: Option<usize>) -> Stall {
        let order = &self.craft.orders[&id];
        let Some(network) = network else { return Stall::Unpowered };
        if self.devices.get(&order.rack).is_some_and(|rack| rack.overheated) {
            return Stall::Overheated;
        }
        if !self.devices.get(&order.rack).is_some_and(|rack| rack.powered) {
            return Stall::Unpowered;
        }
        let shared = self.shared_machines(network);
        let in_reach = |machine: &DeviceId| self.topology.network_index(*machine) == Some(network) || shared.contains(machine);
        let fabricator =
            self.craft.fabricators.iter().any(|machine| in_reach(machine) && self.devices.get(machine).is_some_and(|device| device.powered));
        if order.steps.iter().any(OrderStep::unlucky) {
            return Stall::Unlucky;
        }
        let waiting = |kind: ProgramKind| order.steps.iter().any(|step| step.waiting > 0 && step.program.kind() == kind);
        if waiting(ProgramKind::Craft) && !fabricator {
            return Stall::NoFabricator;
        }
        let automate = |program: &Program| {
            self.craft.automates.iter().any(|machine| {
                in_reach(machine)
                    && self.devices.get(machine).is_some_and(|device| device.powered && device.programs.iter().flatten().any(|p| p == program))
            })
        };
        if order.steps.iter().any(|step| step.waiting > 0 && step.program.kind() == ProgramKind::Processing && !automate(&step.program)) {
            return Stall::NoAutomate;
        }
        if self.network_cores(network).is_empty() {
            return Stall::NoProcessor;
        }
        Stall::Waiting
    }

    /// Un craft à probabilité qui a fait ses essais prévus sans obtenir assez relance un essai,
    /// avec des ingrédients pris au stock, jusqu'au maximum d'essais (spec 7.3). Vrai si un essai
    /// a été ajouté.
    fn retry_unlucky(&mut self, id: OrderId, network: usize) -> bool {
        let order = &self.craft.orders[&id];
        let Some(index) = order.steps.iter().position(|step| {
            step.program.uncertain() && step.waiting == 0 && step.running == 0 && step.made < step.needed && step.tries < step.max_tries()
        }) else {
            return false;
        };
        let inputs = order.steps[index].program.inputs().to_vec();
        // Ce que la RAM garde d'abord, puis le stock.
        let lacking: Vec<(ResourceKey, u128)> = inputs
            .iter()
            .map(|&(key, per)| (key, per.saturating_sub(order.held.get(&key).copied().unwrap_or(0))))
            .filter(|&(_, lacking)| lacking > 0)
            .collect();
        if lacking.iter().any(|&(key, amount)| self.available_in(network, key) < amount) {
            return false;
        }
        for (key, amount) in lacking {
            let taken = self.extract_from(network, key, amount);
            *self.craft.orders.get_mut(&id).expect("listée").held.entry(key).or_insert(0) += taken;
        }
        self.craft.orders.get_mut(&id).expect("listée").steps[index].waiting += 1;
        true
    }

    /// Les cœurs des serveurs de calcul d'un réseau, avec le nombre de lots que chacun envoie
    /// par seconde.
    /// Les cœurs du réseau, puis ceux que lui prêtent ses amis (les premiers de leurs serveurs).
    fn network_cores(&self, network: usize) -> Vec<(CoreRef, u32)> {
        let mut cores = self.own_cores(network);
        for (partner, lent) in self.lent_cores(network) {
            cores.extend(self.own_cores(partner).into_iter().take(lent as usize));
        }
        cores
    }

    fn own_cores(&self, network: usize) -> Vec<(CoreRef, u32)> {
        let mut cores = Vec::new();
        for &rack in &self.craft.computes {
            if self.topology.network_index(rack) != Some(network) {
                continue;
            }
            let Some(device) = self.devices.get(&rack) else { continue };
            for (server, kind) in device.servers.iter().enumerate() {
                if *kind != Some(ServerKind::Compute) {
                    continue;
                }
                for place in 0..COMPUTE_PROCESSORS {
                    if let Some(Part::Processor(processor)) = device.parts[server * COMPUTE_PARTS + place] {
                        let tier = self.balance.processor(processor);
                        for core in 0..tier.cores {
                            cores.push((CoreRef { rack, server, place, core }, tier.lots_per_second));
                        }
                    }
                }
            }
        }
        cores
    }

    /// Les fabricateurs et les cœurs libres d'un réseau, calculés une fois par tick.
    fn free_of(&self, network: usize) -> Free {
        let now = self.ticks;
        // Les machines du réseau, puis celles que prêtent ses amis.
        let shared = self.shared_machines(network);
        let in_reach = |id: &DeviceId| self.topology.network_index(*id) == Some(network) || shared.contains(id);
        let machines = self
            .craft
            .fabricators
            .iter()
            .copied()
            .filter(|id| in_reach(id) && self.devices.get(id).is_some_and(|device| device.powered && device.lot.is_none()))
            .collect();
        let mut cores: Vec<CoreRef> = self
            .network_cores(network)
            .into_iter()
            .map(|(core, _)| core)
            .filter(|core| !self.craft.busy_cores.contains(core) && self.craft.cores_next.get(core).is_none_or(|&next| next <= now))
            .collect();
        // Les premiers cœurs servent d'abord : on les prend par la fin.
        cores.reverse();
        let automates = self
            .craft
            .automates
            .iter()
            .copied()
            .filter(|id| {
                in_reach(id)
                    && self.devices.get(id).is_some_and(|device| {
                        device.powered && device.lot.is_none() && device.automate.as_ref().is_some_and(|config| config.push.is_some())
                    })
            })
            .collect();
        Free { machines, automates, cores }
    }

    /// Envoie les lots d'une commande tant qu'il y a des ingrédients, des machines et des cœurs
    /// libres (spec 7.4) : un fabricateur pour une recette d'établi, l'automate qui a la clé pour
    /// un traitement. Vrai si un lot est parti.
    fn dispatch(&mut self, id: OrderId, network: usize, free: &mut HashMap<usize, Free>, externals: &mut dyn Externals) -> bool {
        let mut sent = false;
        if !self.devices.get(&self.craft.orders[&id].rack).is_some_and(|rack| rack.powered) {
            return false;
        }
        for step in 0..self.craft.orders[&id].steps.len() {
            loop {
                let order = &self.craft.orders[&id];
                let program = order.steps[step].program.clone();
                let waiting = order.steps[step].waiting;
                let ready = program
                    .inputs()
                    .iter()
                    .map(|(key, per)| order.held.get(key).copied().unwrap_or(0) / per)
                    .min()
                    .unwrap_or(0);
                if waiting == 0 || ready == 0 {
                    break;
                }
                if !free.contains_key(&network) {
                    free.insert(network, self.free_of(network));
                }
                let pool = free.get_mut(&network).expect("calculé");
                // Une machine ou un cœur prêté a pu servir l'autre réseau du lien ce tick-ci.
                while pool.cores.last().is_some_and(|core| self.craft.busy_cores.contains(core)) {
                    pool.cores.pop();
                }
                while pool.machines.front().is_some_and(|machine| self.devices.get(machine).is_none_or(|device| device.lot.is_some())) {
                    pool.machines.pop_front();
                }
                let Some(core) = pool.cores.last().copied() else { return sent };
                let launched = match program.kind() {
                    ProgramKind::Craft => {
                        let Some(machine) = pool.machines.pop_front() else { break };
                        self.send_to_fabricator(id, step, machine, core, waiting.min(ready));
                        true
                    }
                    ProgramKind::Processing => {
                        let holders: Vec<DeviceId> = pool
                            .automates
                            .iter()
                            .copied()
                            .filter(|machine| {
                                self.devices.get(machine).is_some_and(|device| device.lot.is_none() && device.programs.iter().flatten().any(|p| *p == program))
                            })
                            .collect();
                        let mut launched = false;
                        for machine in holders {
                            if self.send_to_automate(id, step, machine, core, waiting.min(ready), externals) {
                                launched = true;
                                break;
                            }
                        }
                        // Ses automates sont pris, ou leur machine est pleine : à un autre tick.
                        if !launched {
                            break;
                        }
                        let pool = free.get_mut(&network).expect("calculé");
                        let busy: Vec<DeviceId> = pool.automates.iter().copied().filter(|m| self.devices.get(m).is_some_and(|d| d.lot.is_some())).collect();
                        pool.automates.retain(|machine| !busy.contains(machine));
                        true
                    }
                };
                if launched {
                    free.get_mut(&network).expect("calculé").cores.pop();
                    sent = true;
                }
            }
        }
        sent
    }

    /// Le cœur `core` envoie au fabricateur `machine` un lot de l'étape `step`, au plus ce que le
    /// fabricateur fait en une seconde.
    fn send_to_fabricator(&mut self, id: OrderId, step: usize, machine: DeviceId, core: CoreRef, most: u128) {
        let spec = self.devices.get(&machine).and_then(|device| self.balance.machine(device.kind)).expect("fabricateur");
        let size = most.min(u128::from(spec.speed.max(1)));
        let inputs = self.take_lot_inputs(id, step, size);
        self.add_lot(id, step, machine, core, size, inputs, None, spec);
    }

    /// Le cœur `core` envoie à l'automate `machine` un lot de l'étape `step` : tous ses
    /// ingrédients d'un coup dans la machine, ou rien (spec 7.5). Faux si la machine ne peut pas
    /// tout prendre, ou n'est pas vide en mode « attendre ».
    fn send_to_automate(&mut self, id: OrderId, step: usize, machine: DeviceId, core: CoreRef, most: u128, externals: &mut dyn Externals) -> bool {
        let Some(config) = self.devices.get(&machine).and_then(|device| device.automate.as_deref()).cloned() else { return false };
        let (Some(push), Some(pull)) = (config.push, config.pull) else { return false };
        if config.wait_empty && !externals.offered(pull, &PortFilter::default()).is_empty() {
            return false;
        }
        let program = self.craft.orders[&id].steps[step].program.clone();
        // Chaque ingrédient entre par sa face de la machine, ou par celle qui touche l'automate.
        let target = |key: ResourceKey| program.input_face(key).and_then(|side| config.faces[side.index()]).unwrap_or(push);
        let mut size = most.min(MACHINE_LOT);
        for &(key, per) in program.inputs() {
            size = size.min(externals.space(target(key), key, per * size) / per);
        }
        if size == 0 {
            return false;
        }
        let inputs = self.take_lot_inputs(id, step, size);
        // Les ingrédients entrent dans la machine ; ce qu'elle refuse au dernier moment revient
        // dans la RAM de la commande.
        let mut pushed = BTreeMap::new();
        for (&key, &amount) in &inputs {
            let accepted = externals.put(target(key), key, amount).min(amount);
            if accepted < amount {
                *self.craft.orders.get_mut(&id).expect("listée").held.entry(key).or_insert(0) += amount - accepted;
            }
            if accepted > 0 {
                pushed.insert(key, accepted);
                self.craft.ledger.entry(key).or_default().consumed += accepted;
            }
        }
        let expected = if program.uncertain() {
            BTreeMap::new()
        } else {
            program.outputs().iter().map(|&(key, per)| (key, per * size)).collect()
        };
        let spec = Machine { bandwidth: 0, speed: 0 };
        self.add_lot(id, step, machine, core, size, pushed, Some(MachineLot { expected, idle: 0 }), spec);
        true
    }

    /// Les ingrédients de `size` exécutions de l'étape `step`, retirés de la RAM de la commande.
    fn take_lot_inputs(&mut self, id: OrderId, step: usize, size: u128) -> BTreeMap<ResourceKey, u128> {
        let order = self.craft.orders.get_mut(&id).expect("listée");
        let mut inputs = BTreeMap::new();
        for &(key, per) in order.steps[step].program.inputs() {
            let held = order.held.get_mut(&key).expect("compté juste avant");
            *held -= per * size;
            if *held == 0 {
                order.held.remove(&key);
            }
            inputs.insert(key, per * size);
        }
        inputs
    }

    #[allow(clippy::too_many_arguments)]
    fn add_lot(
        &mut self,
        id: OrderId,
        step: usize,
        machine: DeviceId,
        core: CoreRef,
        size: u128,
        inputs: BTreeMap<ResourceKey, u128>,
        on_machine: Option<MachineLot>,
        spec: Machine,
    ) {
        let now = self.ticks;
        let order = self.craft.orders.get_mut(&id).expect("listée");
        order.steps[step].waiting -= size;
        order.steps[step].running += size;
        order.steps[step].tries += size;
        order.progress = now;
        let rack = order.rack;
        let lot_id = TransferId(self.next_transfer);
        self.next_transfer += 1;
        let per_second = self.balance.processor(self.processor_of(core)).lots_per_second.max(1);
        // Une baie chaude espace les lots de ses cœurs (spec 3.2).
        let pause = TICKS_PER_SECOND.div_ceil(u64::from(per_second)) * 100 / self.heat_speed(core.rack).max(1);
        self.craft.cores_next.insert(core, now + pause);
        self.craft.busy_cores.insert(core);
        self.devices.get_mut(&machine).expect("libre").lot = Some(lot_id);
        let lot = Lot {
            order: id,
            step,
            machine,
            rack,
            core: Some(core),
            on_machine,
            size,
            left: size,
            inputs,
            outputs: BTreeMap::new(),
            spec,
            credit: 0,
            bandwidth: None,
            working: false,
        };
        self.craft.lots.insert(lot_id, lot);
    }

    /// Les lots d'automate reprennent les résultats de leur machine (spec 7.5). Un craft certain
    /// est fini quand tous ses résultats sont là ; un craft à probabilité, quand ses ingrédients
    /// sont consommés et que rien ne sort plus depuis un moment. Vrai si quelque chose a bougé.
    pub(super) fn run_machine_lots(&mut self, externals: &mut dyn Externals) -> bool {
        let mut changed = false;
        let ids: Vec<TransferId> = self.craft.lots.iter().filter(|(_, lot)| lot.on_machine.is_some()).map(|(&id, _)| id).collect();
        for id in ids {
            let lot = &self.craft.lots[&id];
            let machine = lot.machine;
            let Some(pull) = self.devices.get(&machine).filter(|device| device.powered).and_then(|device| device.automate.as_ref()?.pull) else {
                continue;
            };
            let program = self.craft.orders[&lot.order].steps[lot.step].program.clone();
            let mut pulled = false;
            for &(key, per) in program.outputs() {
                let lot = &self.craft.lots[&id];
                let machine_lot = lot.on_machine.as_ref().expect("lot d'automate");
                let cap = if program.uncertain() {
                    (per * lot.size).saturating_sub(lot.outputs.get(&key).copied().unwrap_or(0))
                } else {
                    machine_lot.expected.get(&key).copied().unwrap_or(0)
                };
                if cap == 0 {
                    continue;
                }
                let available = externals.available(pull, key, cap);
                let taken = if available == 0 { 0 } else { externals.take(pull, key, available).min(available) };
                if taken == 0 {
                    continue;
                }
                pulled = true;
                self.craft.ledger.entry(key).or_default().produced += taken;
                let lot = self.craft.lots.get_mut(&id).expect("listé");
                *lot.outputs.entry(key).or_insert(0) += taken;
                if let Some(expected) = lot.on_machine.as_mut().expect("lot d'automate").expected.get_mut(&key) {
                    *expected -= taken;
                }
            }
            let consumed = program.inputs().iter().all(|&(key, _)| externals.available(pull, key, 1) == 0);
            let lot = self.craft.lots.get_mut(&id).expect("listé");
            let machine_lot = lot.on_machine.as_mut().expect("lot d'automate");
            machine_lot.idle = if pulled || !consumed { 0 } else { machine_lot.idle + 1 };
            let done = if program.uncertain() {
                machine_lot.idle >= MACHINE_IDLE
            } else {
                machine_lot.expected.values().all(|&amount| amount == 0)
            };
            changed |= pulled;
            if done {
                self.finish_machine_lot(id);
                changed = true;
            }
        }
        changed
    }

    /// Un lot d'automate rentre (fini, ou abandonné avec son automate) : ses résultats vont
    /// dans la RAM de sa commande.
    fn finish_machine_lot(&mut self, id: TransferId) {
        let Some(lot) = self.craft.lots.remove(&id) else { return };
        self.release_lot(id, &lot);
        self.note_crafted(lot.machine, lot.rack, &lot.outputs);
        let now = self.ticks;
        let Some(order) = self.craft.orders.get_mut(&lot.order) else { return };
        let step = &mut order.steps[lot.step];
        step.running -= lot.size;
        if step.program.uncertain() {
            step.made += lot.outputs.get(&step.program.product().0).copied().unwrap_or(0);
            // Assez de produits : les essais qui restent ne partiront pas.
            if step.made >= step.needed {
                step.waiting = 0;
            }
        }
        for (key, amount) in lot.outputs {
            *order.held.entry(key).or_insert(0) += amount;
        }
        order.progress = now;
    }

    /// La chaleur des processeurs de chaque baie à la dernière seconde, en dixièmes de °C :
    /// chacun chauffe au prorata de ses cœurs qui ont travaillé (un lot qui avance, ou envoyé
    /// depuis moins d'une seconde). Un lot qui attend sa baie ou sa machine ne chauffe pas : une
    /// baie en pause refroidit, même si ses lots gardent leur cœur.
    pub(super) fn core_heat(&self) -> HashMap<DeviceId, u64> {
        let active = self.active_cores();
        let mut per_processor: BTreeMap<(DeviceId, usize, usize), u64> = BTreeMap::new();
        for core in active {
            *per_processor.entry((core.rack, core.server, core.place)).or_insert(0) += 1;
        }
        let mut heat = HashMap::new();
        for ((rack, server, place), busy) in per_processor {
            let Some(Part::Processor(processor)) = self.devices.get(&rack).and_then(|device| device.parts[server * COMPUTE_PARTS + place])
            else {
                continue;
            };
            let tier = self.balance.processor(processor);
            let cores = u64::from(tier.cores.max(1));
            *heat.entry(rack).or_insert(0) += (tier.heat * busy.min(cores)).div_ceil(cores);
        }
        heat
    }

    /// Les cœurs qui ont travaillé à la dernière seconde : un lot qui avance, ou envoyé depuis
    /// moins d'une seconde.
    fn active_cores(&self) -> HashSet<CoreRef> {
        let now = self.ticks;
        let recent = self.craft.cores_next.iter().filter(|&(_, &next)| next + TICKS_PER_SECOND > now).map(|(&core, _)| core);
        let working = self.craft.lots.values().filter(|lot| lot.working).filter_map(|lot| lot.core);
        working.chain(recent).collect()
    }

    /// Les cœurs actifs de chaque baie.
    pub(super) fn active_core_counts(&self) -> HashMap<DeviceId, u64> {
        let mut counts = HashMap::new();
        for core in self.active_cores() {
            *counts.entry(core.rack).or_insert(0) += 1;
        }
        counts
    }

    fn processor_of(&self, core: CoreRef) -> crate::craft::Processor {
        match self.devices.get(&core.rack).and_then(|rack| rack.parts[core.server * COMPUTE_PARTS + core.place]) {
            Some(Part::Processor(processor)) => processor,
            // Le processeur a été retiré depuis : le plus lent.
            _ => crate::craft::Processor::Basic,
        }
    }

    /// Un lot travaille quand sa machine et sa baie sont alimentées et dans le même réseau ;
    /// sinon il attend, sans perdre ce qu'il porte.
    pub(super) fn check_lots(&mut self) {
        // Un lot d'automate ne prend pas de bande passante : sa machine n'est pas sur le réseau.
        let ids: Vec<TransferId> = self.craft.lots.iter().filter(|(_, lot)| lot.on_machine.is_none()).map(|(&id, _)| id).collect();
        for id in ids {
            let lot = &self.craft.lots[&id];
            let (machine, rack) = (lot.machine, lot.rack);
            let powered = |device: DeviceId| self.devices.get(&device).is_some_and(|device| device.powered);
            let network = self.topology.network_index(machine);
            let rack_network = self.topology.network_index(rack);
            // Une machine prêtée par un ami travaille pour la baie de l'autre réseau du lien.
            let reached = match (network, rack_network) {
                (Some(a), Some(b)) => a == b || self.linked(a, b),
                _ => false,
            };
            let should = powered(machine) && powered(rack) && reached;
            if should == lot.working {
                continue;
            }
            self.track(machine, should);
            self.track(rack, should);
            let lot = self.craft.lots.get_mut(&id).expect("listé");
            lot.working = should;
            lot.bandwidth = None;
            self.flow_dirty = true;
        }
    }

    /// Les crafts des lots, à la vitesse de leur fabricateur et selon leur bande passante, comme
    /// les déplacements des transferts (spec 1.4). Un lot fini rend ses produits à sa commande.
    pub(super) fn run_lots(&mut self) -> bool {
        let now = self.ticks;
        let mut changed = false;
        let ids: Vec<TransferId> = self.craft.lots.keys().copied().collect();
        for id in ids {
            let lot = self.craft.lots.get_mut(&id).expect("listé");
            let Some(bandwidth) = lot.bandwidth.filter(|_| lot.working) else { continue };
            let gain = bandwidth.granted * bandwidth.speed;
            let cost = TICKS_PER_SECOND * bandwidth.demand;
            lot.credit = (lot.credit + gain).min(gain + cost);
            let crafts = u128::from(lot.credit / cost).min(lot.left);
            if crafts == 0 {
                continue;
            }
            lot.credit -= u64::try_from(crafts).expect("borné par le crédit") * cost;
            lot.left -= crafts;
            changed = true;
            let order = lot.order;
            let step = lot.step;
            let program = self.craft.orders[&order].steps[step].program.clone();
            let lot = self.craft.lots.get_mut(&id).expect("listé");
            for &(key, per) in program.inputs() {
                let input = lot.inputs.get_mut(&key).expect("ingrédients du lot");
                *input -= per * crafts;
                if *input == 0 {
                    lot.inputs.remove(&key);
                }
                self.craft.ledger.entry(key).or_default().consumed += per * crafts;
            }
            for &(key, per) in program.outputs() {
                *lot.outputs.entry(key).or_insert(0) += per * crafts;
                self.craft.ledger.entry(key).or_default().produced += per * crafts;
            }
            if lot.left > 0 {
                continue;
            }
            let lot = self.craft.lots.remove(&id).expect("listé");
            self.release_lot(id, &lot);
            self.note_crafted(lot.machine, lot.rack, &lot.outputs);
            let order = self.craft.orders.get_mut(&lot.order).expect("un lot a sa commande");
            for (key, amount) in lot.outputs {
                *order.held.entry(key).or_insert(0) += amount;
            }
            order.steps[lot.step].running -= lot.size;
            order.progress = now;
        }
        changed
    }

    /// Les réseaux de la machine et de la baie de chaque lot.
    pub(super) fn lot_networks(&self) -> Vec<(usize, usize)> {
        self.craft
            .lots
            .values()
            .filter_map(|lot| Some((self.topology.network_index(lot.machine)?, self.topology.network_index(lot.rack)?)))
            .collect()
    }

    /// Pour le partage de la bande passante : (lot, fabricateur, baie, demande).
    pub(super) fn lot_work(&self) -> impl Iterator<Item = (TransferId, DeviceId, DeviceId, u64)> + '_ {
        self.craft.lots.iter().filter(|(_, lot)| lot.working).map(|(&id, lot)| (id, lot.machine, lot.rack, lot.demand()))
    }

    // --- Sauvegarde -----------------------------------------------------------------------------

    /// Les commandes à sauvegarder, lots de fabricateur repliés : ce qu'un tel lot porte revient
    /// dans la RAM de sa commande, et ses exécutions pas faites redeviennent à envoyer. Les lots
    /// d'automate sont rendus à part : leurs ingrédients sont dans la machine.
    pub(crate) fn saved_orders(&self) -> Vec<(OrderId, Order, Vec<SavedMachineLot>)> {
        let mut orders: BTreeMap<OrderId, Order> = self.craft.orders.clone();
        let mut machine_lots: BTreeMap<OrderId, Vec<SavedMachineLot>> = BTreeMap::new();
        for lot in self.craft.lots.values() {
            let Some(order) = orders.get_mut(&lot.order) else { continue };
            if let Some(machine_lot) = &lot.on_machine {
                machine_lots.entry(lot.order).or_default().push(SavedMachineLot {
                    step: lot.step,
                    automate: lot.machine,
                    size: lot.size,
                    pushed: lot.inputs.iter().map(|(&key, &amount)| (key, amount)).collect(),
                    outputs: lot.outputs.iter().map(|(&key, &amount)| (key, amount)).collect(),
                    expected: machine_lot.expected.iter().map(|(&key, &amount)| (key, amount)).collect(),
                });
                continue;
            }
            for (&key, &amount) in lot.inputs.iter().chain(&lot.outputs) {
                *order.held.entry(key).or_insert(0) += amount;
            }
            let step = &mut order.steps[lot.step];
            step.running -= lot.size;
            step.waiting += lot.left;
            step.tries -= lot.left;
        }
        orders.into_iter().map(|(id, order)| (id, order, machine_lots.remove(&id).unwrap_or_default())).collect()
    }

    /// Une commande relue, avec ses lots d'automate encore dehors. Un lot dont l'automate n'est
    /// plus là rentre tout de suite avec ce qu'il avait repris.
    pub(crate) fn restore_order(&mut self, id: OrderId, order: Order, lots: Vec<SavedMachineLot>) {
        self.craft.next_order = self.craft.next_order.max(id.0 + 1);
        let rack = order.rack;
        self.craft.orders.insert(id, order);
        for saved in lots {
            let lot_id = TransferId(self.next_transfer);
            self.next_transfer += 1;
            let lot = Lot {
                order: id,
                step: saved.step,
                machine: saved.automate,
                rack,
                core: None,
                on_machine: Some(MachineLot { expected: saved.expected.into_iter().collect(), idle: 0 }),
                size: saved.size,
                left: saved.size,
                inputs: saved.pushed.into_iter().collect(),
                outputs: saved.outputs.into_iter().collect(),
                spec: Machine { bandwidth: 0, speed: 0 },
                credit: 0,
                bandwidth: None,
                working: false,
            };
            let free = self.devices.get(&saved.automate).is_some_and(|device| device.automate.is_some() && device.lot.is_none());
            if let Some(step) = self.craft.orders.get_mut(&id).and_then(|order| order.steps.get_mut(saved.step)) {
                step.running += saved.size;
            }
            self.craft.lots.insert(lot_id, lot);
            if free {
                self.devices.get_mut(&saved.automate).expect("vérifié").lot = Some(lot_id);
            } else {
                self.finish_machine_lot(lot_id);
            }
        }
    }
}

/// Un lot d'automate sauvegardé.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedMachineLot {
    pub step: usize,
    pub automate: DeviceId,
    pub size: u128,
    /// Ce qu'il a poussé dans la machine.
    pub pushed: Vec<(ResourceKey, u128)>,
    /// Ce qu'il en a déjà repris.
    pub outputs: Vec<(ResourceKey, u128)>,
    /// Ce qu'il attend encore (un craft certain).
    pub expected: Vec<(ResourceKey, u128)>,
}

impl Order {
    /// Une commande relue d'une sauvegarde. Ses étapes ont `running` à 0 : les lots d'automate
    /// encore dehors s'y ajoutent à leur restauration.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn restored(
        target: (ResourceKey, u128),
        rack: DeviceId,
        server: usize,
        ram: u128,
        held: BTreeMap<ResourceKey, u128>,
        steps: Vec<OrderStep>,
        cancelled: bool,
        now: u64,
    ) -> Order {
        let state = if cancelled { OrderState::Cancelled } else { OrderState::Running };
        Order { target, rack, server, ram, held, steps, state, stall: None, progress: now, retry: 0 }
    }
}

/// Le genre d'appareil qui garde des programmes.
pub(super) fn keeps_programs(kind: DeviceKind) -> usize {
    match kind {
        DeviceKind::Fabricator(_) | DeviceKind::Automate => FABRICATOR_PROGRAMS,
        _ => 0,
    }
}
