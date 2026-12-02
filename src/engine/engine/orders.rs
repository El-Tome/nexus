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

use super::{Bandwidth, Engine, TickReport, TransferId};
use crate::balance::{KO_PER_MO, Machine, TICKS_PER_SECOND};
use crate::craft::{self, COMPUTE_PARTS, COMPUTE_PROCESSORS, Part, PlanBudget, PlanOutcome, Program, ProgramKind};
use crate::medium::ServerKind;
use crate::resource::ResourceKey;
use crate::topology::{DeviceId, DeviceKind};
use crate::worker::{Compute, Job};

/// Clés USB d'un fabricateur : autant de programmes.
pub const FABRICATOR_PROGRAMS: usize = 9;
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
    /// Le stockage du réseau est plein : ce qu'elle livre attend dans sa RAM.
    NoRoom,
    /// Ses lots attendent leurs ingrédients, ou des machines occupées.
    Waiting,
}

/// Une étape du plan, dans une commande.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderStep {
    pub program: Program,
    /// Exécutions pas encore envoyées.
    pub waiting: u128,
    /// Exécutions parties dans des lots.
    pub running: u128,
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
        self.steps.iter().all(|step| step.waiting == 0 && step.running == 0)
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

/// Un lot parti vers un fabricateur.
#[derive(Clone, Debug)]
pub(crate) struct Lot {
    order: OrderId,
    step: usize,
    pub(super) machine: DeviceId,
    pub(super) rack: DeviceId,
    core: CoreRef,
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
    cores: Vec<CoreRef>,
}

impl Engine {
    // --- Programmes et pièces ----------------------------------------------------------------

    /// Met une clé USB (son programme) dans l'emplacement `index` d'un fabricateur. Le rend si
    /// l'emplacement est pris ou absent, ou si ce n'est pas une recette d'établi.
    pub fn insert_program(&mut self, id: DeviceId, index: usize, program: Program) -> Result<(), Program> {
        if program.kind() != ProgramKind::Craft {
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

    fn programs_of(&self, network: usize) -> Vec<Program> {
        let mut programs: Vec<Program> = Vec::new();
        for id in &self.craft.fabricators {
            if self.topology.network_index(*id) != Some(network) {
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
        self.refresh_for_reading();
        self.topology.network_index(id)?;
        let plan = PlanId(self.craft.next_plan);
        self.craft.next_plan += 1;
        let request = PlanRequest { device: id, key, amount, status: PlanStatus::Computing, job: None };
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
        let request = PlanRequest { device: id, key, amount, status: PlanStatus::Computing, job: None };
        self.craft.plans.insert(plan, request);
        self.start_plan(plan, true);
        Some(plan)
    }

    /// (Re)lance le calcul d'un plan sur l'état actuel du réseau, ici ou sur un worker.
    fn start_plan(&mut self, plan: PlanId, inline: bool) {
        let Some(request) = self.craft.plans.get(&plan) else { return };
        let (device, key, amount) = (request.device, request.key, request.amount);
        let Some(network) = self.topology.network_index(device) else {
            let request = self.craft.plans.get_mut(&plan).expect("vérifié");
            request.status = PlanStatus::Done(PlanOutcome::Missing(vec![(key, amount)]));
            return;
        };
        let programs = self.programs_of(network);
        let stock = self.plan_stock(network, key, &programs);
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
    fn plan_stock(&self, network: usize, key: ResourceKey, programs: &[Program]) -> HashMap<ResourceKey, u128> {
        let mut stock = HashMap::new();
        let mut queue = vec![key];
        let mut seen = HashSet::from([key]);
        while let Some(wanted) = queue.pop() {
            stock.insert(wanted, self.available_in(network, wanted));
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

    /// Ce que le réseau peut sortir de cet objet maintenant : sur les supports alimentés.
    pub(super) fn available_in(&self, network: usize, key: ResourceKey) -> u128 {
        self.holders
            .of(key)
            .filter(|slot| self.topology.network_index(slot.device) == Some(network))
            .filter_map(|slot| {
                let device = self.devices.get(&slot.device).filter(|device| device.powered)?;
                Some(device.slots.get(slot.index)?.as_ref()?.amount(key))
            })
            .sum()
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
        self.refresh_for_reading();
        let request = self.craft.plans.get(&plan).ok_or(LaunchError::Unknown)?;
        let ready = match &request.status {
            PlanStatus::Computing => return Err(LaunchError::Computing),
            PlanStatus::Done(PlanOutcome::Ready(ready)) => ready.clone(),
            PlanStatus::Done(_) => return Err(LaunchError::NotPossible),
        };
        let network = self.topology.network_index(request.device).ok_or(LaunchError::NoNetwork)?;
        if ready.from_stock.iter().any(|&(key, amount)| self.available_in(network, key) < amount) {
            self.start_plan(plan, self.compute == Compute::Inline);
            return Err(LaunchError::StockChanged);
        }
        let (rack, server) = self.free_compute(network, ready.ram).ok_or(LaunchError::NoRam)?;
        let mut held = BTreeMap::new();
        for &(key, amount) in &ready.from_stock {
            let taken = self.extract_from(network, key, amount);
            debug_assert_eq!(taken, amount, "vérifié juste avant, dans le même appel");
            *held.entry(key).or_insert(0) += taken;
        }
        self.craft.plans.remove(&plan);
        let id = OrderId(self.craft.next_order);
        self.craft.next_order += 1;
        let steps = ready.steps.into_iter().map(|step| OrderStep { program: step.program, waiting: step.executions, running: 0 }).collect();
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
    fn extract_from(&mut self, network: usize, key: ResourceKey, max: u128) -> u128 {
        let mut left = max;
        while left > 0 {
            let Some(slot) = self.export_source(network, key) else { break };
            let medium = self.devices.get_mut(&slot.device).and_then(|d| d.slots[slot.index].as_mut()).expect("support choisi");
            let got = medium.extract(key, left);
            if medium.amount(key) == 0 {
                self.holders.remove(key, slot);
            }
            if got == 0 {
                break;
            }
            left -= got;
        }
        if left < max {
            self.journal.push(key);
        }
        max - left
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
            for (&key, &amount) in lot.inputs.iter().chain(&lot.outputs) {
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
        let lots: Vec<TransferId> = self.craft.lots.iter().filter(|(_, lot)| lot.order == id).map(|(&lot, _)| lot).collect();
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
        self.craft.busy_cores.remove(&lot.core);
        if lot.working {
            self.track(lot.machine, false);
            self.track(lot.rack, false);
            self.flow_dirty = true;
        }
    }

    /// Un fabricateur cassé : ses lots reviennent à leur commande, qui les renverra ailleurs.
    /// Son activité a déjà été retirée avec lui.
    pub(super) fn machine_removed(&mut self, id: DeviceId) {
        let lots: Vec<TransferId> = self.craft.lots.iter().filter(|(_, lot)| lot.machine == id).map(|(&lot, _)| lot).collect();
        for lot in lots {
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
    pub(super) fn run_orders(&mut self, report: &mut TickReport) {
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
                report.orders_changed |= self.dispatch(id, network, &mut free);
            }
            let order = &self.craft.orders[&id];
            let stalled = now.saturating_sub(order.progress) >= stall_after;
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
        if !self.devices.get(&order.rack).is_some_and(|rack| rack.powered) {
            return Stall::Unpowered;
        }
        let fabricator = self.craft.fabricators.iter().any(|machine| {
            self.topology.network_index(*machine) == Some(network) && self.devices.get(machine).is_some_and(|device| device.powered)
        });
        if !fabricator {
            return Stall::NoFabricator;
        }
        if self.network_cores(network).is_empty() {
            return Stall::NoProcessor;
        }
        Stall::Waiting
    }

    /// Les cœurs des serveurs de calcul d'un réseau, avec le nombre de lots que chacun envoie
    /// par seconde.
    fn network_cores(&self, network: usize) -> Vec<(CoreRef, u32)> {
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
        let machines = self
            .craft
            .fabricators
            .iter()
            .copied()
            .filter(|id| {
                self.topology.network_index(*id) == Some(network)
                    && self.devices.get(id).is_some_and(|device| device.powered && device.lot.is_none())
            })
            .collect();
        let mut cores: Vec<CoreRef> = self
            .network_cores(network)
            .into_iter()
            .map(|(core, _)| core)
            .filter(|core| !self.craft.busy_cores.contains(core) && self.craft.cores_next.get(core).is_none_or(|&next| next <= now))
            .collect();
        // Les premiers cœurs servent d'abord : on les prend par la fin.
        cores.reverse();
        Free { machines, cores }
    }

    /// Envoie les lots d'une commande tant qu'il y a des ingrédients, des fabricateurs et des
    /// cœurs libres (spec 7.4).
    /// Vrai si un lot est parti.
    fn dispatch(&mut self, id: OrderId, network: usize, free: &mut HashMap<usize, Free>) -> bool {
        let now = self.ticks;
        let mut sent = false;
        if !self.devices.get(&self.craft.orders[&id].rack).is_some_and(|rack| rack.powered) {
            return false;
        }
        for step in 0..self.craft.orders[&id].steps.len() {
            loop {
                let order = &self.craft.orders[&id];
                let program = &order.steps[step].program;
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
                let (Some(machine), Some(core)) = (pool.machines.front().copied(), pool.cores.last().copied()) else { return sent };
                pool.machines.pop_front();
                pool.cores.pop();
                let spec = self.devices.get(&machine).and_then(|device| self.balance.machine(device.kind)).expect("fabricateur");
                let size = waiting.min(ready).min(u128::from(spec.speed.max(1)));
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
                order.steps[step].waiting -= size;
                order.steps[step].running += size;
                order.progress = now;
                let rack = order.rack;
                let lot_id = TransferId(self.next_transfer);
                self.next_transfer += 1;
                let per_second = self.balance.processor(self.processor_of(core)).lots_per_second.max(1);
                self.craft.cores_next.insert(core, now + TICKS_PER_SECOND.div_ceil(u64::from(per_second)));
                self.craft.busy_cores.insert(core);
                self.devices.get_mut(&machine).expect("libre").lot = Some(lot_id);
                let lot = Lot {
                    order: id,
                    step,
                    machine,
                    rack,
                    core,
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
                sent = true;
            }
        }
        sent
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
        let ids: Vec<TransferId> = self.craft.lots.keys().copied().collect();
        for id in ids {
            let lot = &self.craft.lots[&id];
            let (machine, rack) = (lot.machine, lot.rack);
            let powered = |device: DeviceId| self.devices.get(&device).is_some_and(|device| device.powered);
            let network = self.topology.network_index(machine);
            let should = powered(machine) && powered(rack) && network.is_some() && network == self.topology.network_index(rack);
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
            let order = self.craft.orders.get_mut(&lot.order).expect("un lot a sa commande");
            for (key, amount) in lot.outputs {
                *order.held.entry(key).or_insert(0) += amount;
            }
            order.steps[lot.step].running -= lot.size;
            order.progress = now;
        }
        changed
    }

    /// Pour le partage de la bande passante : (lot, fabricateur, baie, demande).
    pub(super) fn lot_work(&self) -> impl Iterator<Item = (TransferId, DeviceId, DeviceId, u64)> + '_ {
        self.craft.lots.iter().filter(|(_, lot)| lot.working).map(|(&id, lot)| (id, lot.machine, lot.rack, lot.demand()))
    }

    // --- Sauvegarde -----------------------------------------------------------------------------

    /// Les commandes à sauvegarder, lots repliés : ce qu'un lot porte revient dans la RAM de sa
    /// commande, et ses exécutions pas faites redeviennent à envoyer.
    pub(crate) fn saved_orders(&self) -> Vec<(OrderId, Order)> {
        let mut orders: BTreeMap<OrderId, Order> = self.craft.orders.clone();
        for lot in self.craft.lots.values() {
            let Some(order) = orders.get_mut(&lot.order) else { continue };
            for (&key, &amount) in lot.inputs.iter().chain(&lot.outputs) {
                *order.held.entry(key).or_insert(0) += amount;
            }
            let step = &mut order.steps[lot.step];
            step.running -= lot.size;
            step.waiting += lot.left;
        }
        orders.into_iter().collect()
    }

    pub(crate) fn restore_order(&mut self, id: OrderId, order: Order) {
        self.craft.next_order = self.craft.next_order.max(id.0 + 1);
        self.craft.orders.insert(id, order);
    }
}

impl Order {
    /// Une commande relue d'une sauvegarde, sans lot dehors.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn restored(
        target: (ResourceKey, u128),
        rack: DeviceId,
        server: usize,
        ram: u128,
        held: BTreeMap<ResourceKey, u128>,
        steps: Vec<(Program, u128)>,
        cancelled: bool,
        now: u64,
    ) -> Order {
        let steps: Vec<OrderStep> = steps.into_iter().map(|(program, waiting)| OrderStep { program, waiting, running: 0 }).collect();
        let state = if cancelled {
            OrderState::Cancelled
        } else if steps.iter().all(|step| step.waiting == 0) {
            OrderState::Delivering
        } else {
            OrderState::Running
        };
        Order { target, rack, server, ram, held, steps, state, stall: None, progress: now, retry: 0 }
    }
}

/// Le genre d'appareil qui garde des programmes.
pub(super) fn keeps_programs(kind: DeviceKind) -> usize {
    match kind {
        DeviceKind::Fabricator(_) => FABRICATOR_PROGRAMS,
        _ => 0,
    }
}
