//! L'état d'un niveau (appareils, câbles, transferts) et le tick qui le fait avancer.
//!
//! Le tick suit la conception : la topologie et le partage de la bande passante se calculent sur
//! une vue figée, sur un worker en mode [`Compute::Threads`] ; le thread de tick n'applique que
//! des résultats déjà calculés. Chaque déplacement retire et dépose la même quantité dans le
//! même appel : c'est la file de transactions, seul endroit où des objets changent de place.
//!
//! Coût d'un tick : proportionnel aux transferts et aux réseaux, pas au nombre d'appareils ni de
//! types. Un transfert garde son support tant qu'il reste valable, et le choix d'un support passe
//! par l'index des types.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

mod heat;
mod orders;
mod scheduler;
mod sharing;

pub use heat::{Cooler, EXCHANGER_MODULES, PAUSE_AT, RESUME_BELOW, ROOM_TEMPERATURE, RackHeat, SLOW_FROM, cooling};
pub use scheduler::{Rule, RuleAction, SCHEDULER_RULES, Scheduler, Trigger};
pub use sharing::{ItemShare, JOURNAL_LINES, Link, LinkError, LinkId, ShareEntry, ShareEvent, Shares};

pub use orders::{
    AutomateConfig, Crafted, FABRICATOR_PROGRAMS, LaunchError, NoRemote, Order, OrderId, OrderState, OrderStep, PlanId,
    PlanStatus, RemoteStock, SavedMachineLot, Stall,
};

use crate::balance::{Balance, KO_PER_MO, Machine, TICKS_PER_SECOND};
use crate::craft::{COMPUTE_PARTS, Part, Program};
use crate::flow::{self, FlowRequest};
use crate::index::Holders;
use crate::medium::{Medium, ServerKind, SERVER_SLOT_MEDIA};
use crate::port::{Port, PortFilter, Side};
use crate::resource::ResourceKey;
use crate::topology::{CableKind, DeviceId, DeviceKind, DeviceView, NetworkId, Pos, Topology};
use crate::worker::{Compute, Job, WorkerTimes};

/// Choix de support par tick, au plus : un tick où des milliers de transferts démarrent ou
/// perdent leur support étale le travail sur les ticks suivants au lieu de dépasser son budget.
const PLANS_PER_TICK: usize = 1_024;
/// Dont, au plus, les transferts qui revoient un choix encore valable après un changement de
/// supports, de priorité ou de réseau.
const REPLANS_PER_TICK: usize = 256;

/// Objets qu'un terminal peut déplacer d'un coup, d'avance : une pile.
const TERMINAL_BURST: u64 = 64;
/// Ces objets en crédits (un objet coûte une seconde de vitesse, soit 20 ticks).
const FULL_BURST: u64 = TERMINAL_BURST * TICKS_PER_SECOND;

/// Le tampon d'un onduleur créatif, remis à plein à chaque tick : un milliard de FE, sans fond
/// en pratique.
pub const CREATIVE_ENERGY: u64 = 1_000_000_000;

/// Une position dans le journal du stock (voir [`Engine::stock_changes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct StockCursor {
    epoch: u64,
    seq: u64,
}

/// Un inventaire hors du réseau (coffre, machine, joueur), exposé par la couche de jeu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExternalId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TransferId(pub u64);

/// Les inventaires hors du réseau, tels que la couche de jeu les présente au moteur.
///
/// `available` et `space` ne changent rien (ils prennent `&mut self` parce que la couche de jeu
/// interroge le monde pour répondre). `take` et `put` sont appelés juste après, avec au
/// plus la quantité annoncée, et renvoient ce qui a vraiment bougé : le moteur s'aligne dessus,
/// si bien qu'un inventaire qui refuse au dernier moment ne fait rien perdre.
pub trait Externals {
    fn available(&mut self, inventory: ExternalId, key: ResourceKey, max: u128) -> u128;
    fn space(&mut self, inventory: ExternalId, key: ResourceKey, max: u128) -> u128;
    fn take(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128;
    fn put(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128;

    /// Ce qu'un port d'entrée peut prendre dans cet inventaire : les objets que `filter` laisse
    /// passer (voir [`PortFilter::allows`]), dans l'ordre des cases, chacun une fois avec sa
    /// quantité totale. Par défaut rien : un inventaire qu'aucun port ne regarde.
    fn offered(&mut self, inventory: ExternalId, filter: &PortFilter) -> Vec<(ResourceKey, u128)> {
        let _ = (inventory, filter);
        Vec::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// D'un inventaire extérieur vers les supports du réseau.
    Import,
    /// Des supports du réseau vers un inventaire extérieur.
    Export,
}

/// Pourquoi un transfert n'avance pas ce tick. Il reprend seul quand la cause disparaît.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// Aucun support du réseau n'accepte l'objet, ou l'inventaire de destination est plein.
    NoRoom,
    /// L'inventaire source n'a plus l'objet, ou le réseau n'en a plus.
    NothingToMove,
    /// La machine est en pause faute d'énergie, ou pas encore reliée à un réseau.
    Unpowered,
}

/// La bande passante d'un transfert au dernier partage, en Ko/s (1 Mo/s = 1 024 Ko/s).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bandwidth {
    /// Ce que la machine prend quand elle travaille.
    pub demand: u64,
    /// Ce que les câbles lui ont laissé : toute sa demande, ou moins si un câble est saturé.
    pub granted: u64,
    /// Vitesse de la machine à pleine bande passante, en objets par seconde.
    pub speed: u64,
}

impl Bandwidth {
    /// Vitesse réelle, en dixièmes d'objet par seconde : la vitesse de la machine, réduite au
    /// prorata de la bande passante obtenue.
    pub fn tenths_per_second(&self) -> u64 {
        self.speed * self.granted * 10 / self.demand.max(1)
    }
}

/// Une demande de déplacement entre un inventaire extérieur et le réseau, via une machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    pub direction: Direction,
    /// La machine par laquelle les objets entrent ou sortent du réseau.
    pub device: DeviceId,
    pub external: ExternalId,
    pub key: ResourceKey,
    pub remaining: u128,
    pub moved: u128,
    pub blocked: Option<Blocked>,
    /// Bande passante obtenue ; `None` quand le transfert est bloqué ou attend encore sa part.
    pub bandwidth: Option<Bandwidth>,
    machine: Machine,
    credit: u64,
    /// Le support que le transfert lit ou écrit, gardé tant qu'il reste valable.
    peer: Option<Slot>,
    /// La génération des supports au moment de ce choix.
    planned: u64,
}

impl Transfer {
    /// Il a un support et rien ne le bloque : il prend sa part de bande passante.
    fn working(&self) -> bool {
        self.peer.is_some() && self.blocked.is_none()
    }

    fn demand(&self) -> u64 {
        self.machine.bandwidth.max(1) * KO_PER_MO
    }
}

/// Un emplacement de support.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Slot {
    pub device: DeviceId,
    pub index: usize,
}

#[derive(Clone, Debug)]
pub struct Device {
    kind: DeviceKind,
    pos: Pos,
    priority: i32,
    slots: Vec<Option<Medium>>,
    /// Les serveurs d'une baie, par emplacement ; vide pour les autres appareils.
    servers: Vec<Option<ServerKind>>,
    energy: u64,
    network_id: Option<NetworkId>,
    powered: bool,
    /// Transferts au travail qui passent par cet appareil (machine ou support) : il est actif
    /// tant qu'il y en a un.
    users: u32,
    /// Crédits d'avance pour les opérations immédiates d'un terminal, à leur dernier calcul.
    burst: u64,
    burst_tick: u64,
    /// Le côté, le filtre et la cadence d'un port ; `None` pour les autres appareils.
    port: Option<Box<Port>>,
    /// Les pièces des serveurs de calcul d'une baie : [`COMPUTE_PARTS`] places par emplacement
    /// de serveur ; vide pour les autres appareils.
    parts: Vec<Option<Part>>,
    /// Les programmes des clés USB d'un fabricateur, par emplacement.
    programs: Vec<Option<Program>>,
    /// Le lot qu'exécute un fabricateur, ou que sert un automate.
    lot: Option<TransferId>,
    /// La machine voisine d'un automate et son réglage.
    automate: Option<Box<AutomateConfig>>,
    /// Les règles d'un planificateur.
    scheduler: Option<Box<Scheduler>>,
    /// Les modules d'un échangeur.
    coolers: Vec<Option<Cooler>>,
    /// Les emplacements qu'un transfert a lus ou écrits depuis la dernière seconde (un bit par
    /// emplacement) : la chaleur d'une baie en dépend.
    active_media: u64,
    /// Une baie en pause par la chaleur : elle compte comme sans énergie.
    overheated: bool,
    /// Une antenne satellite liée à l'autre dimension : elle consomme alors pleinement.
    linked: bool,
}

impl Device {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn restored(
        kind: DeviceKind,
        pos: Pos,
        priority: i32,
        slots: Vec<Option<Medium>>,
        servers: Vec<Option<ServerKind>>,
        energy: u64,
        network_id: Option<NetworkId>,
    ) -> Self {
        Device {
            kind,
            pos,
            priority,
            slots,
            servers,
            energy,
            network_id,
            powered: false,
            users: 0,
            burst: FULL_BURST,
            burst_tick: 0,
            port: kind.is_port().then(|| Box::new(Port::new(Side::Down, PortFilter::default()))),
            parts: vec![None; servers_len(kind) * COMPUTE_PARTS],
            programs: vec![None; orders::keeps_programs(kind)],
            lot: None,
            automate: (kind == DeviceKind::Automate).then(Box::default),
            scheduler: (kind == DeviceKind::Scheduler).then(Box::default),
            coolers: vec![None; coolers_len(kind)],
            active_media: 0,
            overheated: false,
            linked: false,
        }
    }

    /// Une antenne satellite liée.
    pub fn linked(&self) -> bool {
        self.linked
    }

    /// Les modules d'un échangeur, par place.
    pub fn coolers(&self) -> &[Option<Cooler>] {
        &self.coolers
    }

    /// Un échangeur rechargé avec ses modules ; ceux qui n'ont pas de place sont ignorés (ce
    /// sont des copies : les vrais objets sont dans le conteneur du bloc).
    pub(crate) fn with_coolers(mut self, coolers: Vec<Option<Cooler>>) -> Self {
        for (place, cooler) in self.coolers.iter_mut().zip(coolers) {
            *place = cooler;
        }
        self
    }

    /// Une baie en pause par la chaleur.
    pub fn overheated(&self) -> bool {
        self.overheated
    }

    /// La consommation de l'appareil au repos, en FE par tick : celle de son genre, ou celle des
    /// modules d'un échangeur.
    pub(crate) fn idle_power(&self, balance: &Balance) -> u64 {
        match self.kind {
            DeviceKind::Exchanger => self.coolers.iter().flatten().map(|cooler| balance.cooler_power[cooler.index()]).sum(),
            // Une baie : elle-même, plus ses serveurs (spec 13).
            DeviceKind::Rack | DeviceKind::LargeRack => {
                let servers: u64 = self
                    .servers
                    .iter()
                    .flatten()
                    .map(|server| match server {
                        ServerKind::Storage | ServerKind::AdvancedStorage => balance.server_power[0],
                        ServerKind::Compute => balance.server_power[1],
                        ServerKind::Network => balance.server_power[2],
                        ServerKind::Ups(_) => 0,
                    })
                    .sum();
                balance.power(self.kind).idle + servers
            }
            DeviceKind::Satellite if self.linked => balance.satellite_power.active,
            DeviceKind::Satellite => balance.satellite_power.idle,
            kind => balance.power(kind).idle,
        }
    }

    /// Le réglage d'un automate.
    pub fn automate(&self) -> Option<&AutomateConfig> {
        self.automate.as_deref()
    }

    /// Avec le côté et le mode sauvegardés d'un automate.
    pub(crate) fn with_automate(mut self, face: Side, wait_empty: bool) -> Self {
        if let Some(config) = self.automate.as_mut() {
            config.face = face;
            config.wait_empty = wait_empty;
        }
        self
    }

    /// Avec les pièces de ses serveurs de calcul et ses programmes sauvegardés. Ce qui ne trouve
    /// pas sa place (plus de serveur de calcul, emplacement en trop) est rendu.
    pub(crate) fn with_craft(mut self, parts: Vec<Option<Part>>, programs: Vec<Option<Program>>) -> (Self, Vec<Part>, Vec<Program>) {
        let mut extra_parts = Vec::new();
        for (index, part) in parts.into_iter().enumerate() {
            let Some(part) = part else { continue };
            let server = index / COMPUTE_PARTS;
            let fits = self.servers.get(server).copied().flatten() == Some(ServerKind::Compute)
                && crate::craft::part_fits(index % COMPUTE_PARTS, part);
            match self.parts.get_mut(index).filter(|_| fits) {
                Some(slot) => *slot = Some(part),
                None => extra_parts.push(part),
            }
        }
        let mut extra_programs = Vec::new();
        for (index, program) in programs.into_iter().enumerate() {
            let Some(program) = program else { continue };
            match self.programs.get_mut(index) {
                Some(slot) => *slot = Some(program),
                None => extra_programs.push(program),
            }
        }
        (self, extra_parts, extra_programs)
    }

    /// Les pièces des serveurs de calcul, [`COMPUTE_PARTS`] par emplacement de serveur.
    pub fn parts(&self) -> &[Option<Part>] {
        &self.parts
    }

    /// Les programmes des clés USB d'un fabricateur.
    pub fn programs(&self) -> &[Option<Program>] {
        &self.programs
    }

    /// Avec la configuration sauvegardée d'un port (ignorée pour un autre appareil).
    pub(crate) fn with_port(mut self, face: Side, filter: PortFilter) -> Self {
        if let Some(port) = self.port.as_mut() {
            port.configure(face, filter);
        }
        self
    }

    /// Le port qu'est cet appareil, s'il en est un.
    pub fn port(&self) -> Option<&Port> {
        self.port.as_deref()
    }

    /// Le support `index` peut-il exister ? Toujours pour un lecteur ; dans une baie, seulement
    /// dans un serveur posé, et dans la limite de ses supports.
    pub fn slot_usable(&self, index: usize) -> bool {
        if index >= self.slots.len() {
            return false;
        }
        if self.servers.is_empty() {
            return true;
        }
        let (server, media) = (index / SERVER_SLOT_MEDIA, index % SERVER_SLOT_MEDIA);
        self.servers.get(server).copied().flatten().is_some_and(|kind| media < kind.media())
    }

    /// Les serveurs d'une baie, par emplacement.
    pub fn servers(&self) -> &[Option<ServerKind>] {
        &self.servers
    }

    /// L'énergie que l'appareil peut garder, en FE : le tampon de tout appareil ; la réserve d'un
    /// onduleur ; pour une baie, son tampon plus ses modules onduleur (spec 2).
    pub fn capacity(&self, balance: &Balance) -> u64 {
        match self.kind {
            DeviceKind::CreativeUps => CREATIVE_ENERGY,
            DeviceKind::Ups(tier) => balance.ups_capacity[tier.index().min(1)],
            _ => {
                let modules: u64 = self
                    .servers
                    .iter()
                    .flatten()
                    .map(|server| match server {
                        ServerKind::Ups(tier) => balance.ups_module_capacity[tier.index().min(1)],
                        _ => 0,
                    })
                    .sum();
                balance.energy_buffer + modules
            }
        }
    }

    pub fn kind(&self) -> DeviceKind {
        self.kind
    }

    pub fn pos(&self) -> Pos {
        self.pos
    }

    /// Priorité de stockage (spec 5.2) : les objets entrent d'abord dans la plus haute et
    /// sortent d'abord de la plus basse.
    pub fn priority(&self) -> i32 {
        self.priority
    }

    pub fn slots(&self) -> &[Option<Medium>] {
        &self.slots
    }

    /// Énergie dans le tampon de l'appareil, en FE.
    pub fn energy(&self) -> u64 {
        self.energy
    }

    /// L'identifiant de réseau que porte cet appareil, s'il est un ancrage.
    pub fn network_id(&self) -> Option<NetworkId> {
        self.network_id
    }

    /// Faux quand l'appareil est en pause faute d'énergie.
    pub fn powered(&self) -> bool {
        self.powered
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceError {
    /// Un câble ou un appareil occupe déjà ce bloc.
    Occupied,
}

/// Un serveur sorti de sa baie, avec ses supports ou ses pièces à leur place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemovedServer {
    pub kind: ServerKind,
    pub media: Vec<Option<Medium>>,
    /// Les pièces d'un serveur de calcul ; vide pour un serveur de stockage.
    pub parts: Vec<Option<Part>>,
}

/// Ce qui reste d'un appareil cassé : la couche de jeu rend ses supports au joueur.
#[derive(Clone, Debug)]
pub struct RemovedDevice {
    pub kind: DeviceKind,
    /// Les supports d'un lecteur.
    pub media: Vec<Medium>,
    /// Les serveurs d'une baie, chacun avec ses supports ou ses pièces à leur place.
    pub servers: Vec<RemovedServer>,
    /// Les programmes des clés USB d'un fabricateur.
    pub programs: Vec<Program>,
    /// Ce que les commandes d'une baie gardaient et que le réseau n'a pas pu ranger : la couche
    /// de jeu le fait tomber au sol.
    pub loose: Vec<(ResourceKey, u128)>,
    /// Les transferts qui passaient par cet appareil. Les objets non déplacés sont restés dans
    /// leur inventaire.
    pub cancelled: Vec<(TransferId, Transfer)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TickReport {
    /// Objets déplacés ce tick, par transfert.
    pub moved: Vec<(TransferId, u128)>,
    /// Transferts terminés ce tick.
    pub finished: Vec<TransferId>,
    /// Commandes finies ce tick, livrées ou annulées : tout ce qu'elles gardaient est rangé.
    pub orders_done: Vec<OrderId>,
    /// Une commande a avancé ce tick (lot parti ou revenu, craft fait, livraison) : l'état à
    /// sauvegarder a changé.
    pub orders_changed: bool,
}

/// L'énergie d'un réseau (spec 2), tenue à jour au fil des ticks pour ne pas reparcourir ses
/// appareils.
#[derive(Clone, Debug, Default)]
struct NetworkPower {
    /// Somme des tampons de ses appareils, en FE.
    reserve: u64,
    /// Premier rang de `Network::devices` qui peut encore avoir de l'énergie : la facture se
    /// paie dans l'ordre des appareils.
    cursor: usize,
    /// Les classes de pause présentes, de la dernière à s'arrêter à la première, avec la
    /// consommation en veille de chacune.
    classes: Vec<(u8, u64)>,
    /// Pour chaque classe, le surcoût de ses appareils actifs (actif moins veille).
    extra: Vec<u64>,
    /// La classe coupée au dernier tick ; `None` tant que ce n'est pas calculé.
    cutoff: Option<Option<u8>>,
}

type TopologyResult = (Topology, u64, Duration);
type FlowResult = (Vec<(TransferId, u64)>, Duration);

/// L'état de Nexus dans un niveau.
#[derive(Debug)]
pub struct Engine {
    balance: Balance,
    cables: HashMap<Pos, CableKind>,
    devices: BTreeMap<DeviceId, Device>,
    occupied: HashMap<Pos, DeviceId>,
    transfers: BTreeMap<TransferId, Transfer>,
    topology: Arc<Topology>,
    topology_dirty: bool,
    /// Change à chaque nouvelle topologie appliquée.
    topology_version: u64,
    next_device: u64,
    next_network: u64,
    next_transfer: u64,
    ticks: u64,
    holders: Holders,
    /// Change avec les supports, les priorités et les réseaux.
    media_gen: u64,
    /// Les supports de chaque réseau par priorité décroissante, calculés à la demande.
    media_levels: Vec<Option<Vec<(i32, Vec<Slot>)>>>,
    power: Vec<NetworkPower>,
    compute: Compute,
    topology_job: Option<Job<TopologyResult>>,
    flow_job: Option<Job<FlowResult>>,
    flow_dirty: bool,
    times: WorkerTimes,
    /// Les types dont la quantité a changé, dans l'ordre : les terminaux n'envoient que ces écarts.
    journal: Vec<ResourceKey>,
    /// Le numéro du premier élément du journal.
    journal_start: u64,
    /// Change quand les réseaux changent : un terminal relit alors tout son stock.
    stock_epoch: u64,
    /// Choix de support encore permis ce tick.
    plans_left: usize,
    /// Les onduleurs créatifs : leur tampon est remis à plein à chaque tick.
    creative: BTreeSet<DeviceId>,
    /// Les ports, qui cherchent du travail à chaque tick.
    ports: BTreeSet<DeviceId>,
    /// L'autocraft : plans, commandes, lots.
    craft: orders::Crafting,
    /// La chaleur de chaque baie.
    heat: BTreeMap<DeviceId, RackHeat>,
    /// Les bornes Wi-Fi.
    access_points: BTreeSet<DeviceId>,
    /// Ce que chaque réseau voit d'un réseau d'une autre dimension, par une antenne satellite :
    /// tenu à jour par la couche de jeu, qui seule tient les deux moteurs.
    remote_views: HashMap<NetworkId, BTreeMap<ResourceKey, u128>>,
    /// Les liens entre réseaux d'amis.
    links: BTreeMap<sharing::LinkId, sharing::Link>,
    next_link: u64,
    link_cache: sharing::LinkCache,
    /// Une baie au moins est ralentie par la chaleur.
    heat_slowed: bool,
}

impl Engine {
    pub fn new(balance: Balance) -> Self {
        Engine {
            balance,
            cables: HashMap::new(),
            devices: BTreeMap::new(),
            occupied: HashMap::new(),
            transfers: BTreeMap::new(),
            topology: Arc::new(Topology::default()),
            topology_dirty: false,
            topology_version: 0,
            next_device: 1,
            next_network: 1,
            next_transfer: 1,
            ticks: 0,
            holders: Holders::default(),
            media_gen: 1,
            media_levels: Vec::new(),
            power: Vec::new(),
            compute: Compute::Inline,
            topology_job: None,
            flow_job: None,
            flow_dirty: false,
            times: WorkerTimes::default(),
            journal: Vec::new(),
            journal_start: 0,
            stock_epoch: 0,
            plans_left: 0,
            creative: BTreeSet::new(),
            ports: BTreeSet::new(),
            craft: orders::Crafting::new(),
            heat: BTreeMap::new(),
            heat_slowed: false,
            access_points: BTreeSet::new(),
            remote_views: HashMap::new(),
            links: BTreeMap::new(),
            next_link: 1,
            link_cache: sharing::LinkCache::default(),
        }
    }

    pub(crate) fn restored(
        balance: Balance,
        cables: HashMap<Pos, CableKind>,
        devices: BTreeMap<DeviceId, Device>,
        occupied: HashMap<Pos, DeviceId>,
        next_device: u64,
        next_network: u64,
    ) -> Self {
        let mut holders = Holders::default();
        for (&id, device) in &devices {
            for (index, medium) in device.slots.iter().enumerate() {
                for (key, _) in medium.iter().flat_map(Medium::contents) {
                    holders.add(key, Slot { device: id, index });
                }
            }
        }
        let creative = devices.iter().filter(|(_, d)| d.kind == DeviceKind::CreativeUps).map(|(&id, _)| id).collect();
        let ports = devices.iter().filter(|(_, d)| d.port.is_some()).map(|(&id, _)| id).collect();
        let heat = devices.iter().filter(|(_, d)| is_rack(d.kind)).map(|(&id, _)| (id, RackHeat::default())).collect();
        let access_points =
            devices.iter().filter(|(_, d)| matches!(d.kind, DeviceKind::AccessPoint(_))).map(|(&id, _)| id).collect();
        let mut craft = orders::Crafting::new();
        for (&id, device) in &devices {
            if matches!(device.kind, DeviceKind::Fabricator(_)) {
                craft.fabricators.insert(id);
            }
            if device.kind == DeviceKind::Automate {
                craft.automates.insert(id);
            }
            if device.servers.contains(&Some(ServerKind::Compute)) {
                craft.computes.insert(id);
            }
        }
        Engine {
            cables,
            devices,
            occupied,
            creative,
            ports,
            topology_dirty: true,
            next_device,
            next_network,
            holders,
            craft,
            heat,
            access_points,
            ..Engine::new(balance)
        }
    }

    pub(crate) fn counters(&self) -> (u64, u64) {
        (self.next_device, self.next_network)
    }

    pub fn balance(&self) -> &Balance {
        &self.balance
    }

    /// Remplace l'équilibrage en cours de partie (config relue, `/reload`). Rien ne se perd : un
    /// support plus petit que son contenu le garde et n'accepte plus rien ; un tampon plus plein
    /// que le nouveau maximum y est ramené, comme au chargement. Les transferts prennent la
    /// vitesse et la bande passante nouvelles de leur machine ; câbles, switchs et faisceaux sont
    /// revus au tick suivant.
    pub fn set_balance(&mut self, balance: Balance) {
        if balance == self.balance {
            return;
        }
        self.balance = balance;
        let balance = &self.balance;
        for device in self.devices.values_mut() {
            device.energy = device.energy.min(device.capacity(balance));
        }
        for transfer in self.transfers.values_mut() {
            if let Some(machine) = self.devices.get(&transfer.device).and_then(|device| self.balance.machine(device.kind)) {
                transfer.machine = machine;
            }
        }
        // Réserves et consommations tout de suite : le tick suivant paie avec les nouvelles.
        self.power = self.network_power(&self.topology);
        self.media_changed();
        self.topology_dirty = true;
        self.flow_dirty = true;
    }

    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    /// Choisit où tournent les calculs lourds. Par défaut [`Compute::Inline`].
    pub fn set_compute(&mut self, compute: Compute) {
        self.compute = compute;
    }

    pub fn compute(&self) -> Compute {
        self.compute
    }

    /// Durée des derniers calculs de topologie et de partage.
    pub fn worker_times(&self) -> WorkerTimes {
        self.times
    }

    /// Un calcul lourd est-il en cours sur un worker ?
    pub fn workers_busy(&self) -> bool {
        self.topology_job.is_some() || self.flow_job.is_some()
    }

    /// Attend la fin des calculs en cours et applique leurs résultats.
    pub fn wait_for_workers(&mut self) {
        if let Some(job) = self.topology_job.take() {
            self.install_topology(job.wait());
        }
        if let Some(job) = self.flow_job.take() {
            self.install_flow(job.wait(), true);
        }
    }

    // --- Monde : câbles et appareils -----------------------------------------------------------

    pub fn place_cable(&mut self, pos: Pos, kind: CableKind) -> Result<(), PlaceError> {
        if self.cables.contains_key(&pos) || self.occupied.contains_key(&pos) {
            return Err(PlaceError::Occupied);
        }
        self.cables.insert(pos, kind);
        self.topology_dirty = true;
        Ok(())
    }

    pub fn remove_cable(&mut self, pos: Pos) -> Option<CableKind> {
        let kind = self.cables.remove(&pos)?;
        self.topology_dirty = true;
        Some(kind)
    }

    pub fn cable(&self, pos: Pos) -> Option<CableKind> {
        self.cables.get(&pos).copied()
    }

    pub fn cables(&self) -> impl Iterator<Item = (Pos, CableKind)> + '_ {
        self.cables.iter().map(|(&pos, &kind)| (pos, kind))
    }

    pub fn place_device(&mut self, pos: Pos, kind: DeviceKind) -> Result<DeviceId, PlaceError> {
        if self.cables.contains_key(&pos) || self.occupied.contains_key(&pos) {
            return Err(PlaceError::Occupied);
        }
        let id = DeviceId(self.next_device);
        self.next_device += 1;
        let device = Device {
            kind,
            pos,
            priority: 0,
            slots: vec![None; self.balance.slots(kind)],
            servers: vec![None; self.balance.rack_servers(kind)],
            energy: 0,
            network_id: None,
            powered: false,
            users: 0,
            burst: FULL_BURST,
            burst_tick: 0,
            port: kind.is_port().then(|| Box::new(Port::new(Side::Down, PortFilter::default()))),
            parts: vec![None; self.balance.rack_servers(kind) * COMPUTE_PARTS],
            programs: vec![None; orders::keeps_programs(kind)],
            lot: None,
            automate: (kind == DeviceKind::Automate).then(Box::default),
            scheduler: (kind == DeviceKind::Scheduler).then(Box::default),
            coolers: vec![None; coolers_len(kind)],
            active_media: 0,
            overheated: false,
            linked: false,
        };
        if is_rack(kind) {
            self.heat.insert(id, RackHeat::default());
        }
        if matches!(kind, DeviceKind::AccessPoint(_)) {
            self.access_points.insert(id);
        }
        self.devices.insert(id, device);
        self.occupied.insert(pos, id);
        if kind == DeviceKind::CreativeUps {
            self.creative.insert(id);
        }
        if matches!(kind, DeviceKind::Fabricator(_)) {
            self.craft.fabricators.insert(id);
        }
        if kind == DeviceKind::Automate {
            self.craft.automates.insert(id);
        }
        if kind.is_port() {
            self.ports.insert(id);
        }
        self.topology_dirty = true;
        Ok(id)
    }

    /// Casse un appareil. Ses supports reviennent avec leur contenu ; les transferts qui
    /// entraient ou sortaient par lui sont annulés.
    pub fn remove_device(&mut self, id: DeviceId) -> Option<RemovedDevice> {
        let network = self.topology.network_index(id);
        let device = self.devices.remove(&id)?;
        self.occupied.remove(&device.pos);
        self.creative.remove(&id);
        self.ports.remove(&id);
        self.heat.remove(&id);
        self.access_points.remove(&id);
        self.topology_dirty = true;
        if let Some((network, _)) = self.topology.place_of(id) {
            let reserve = &mut self.power[network].reserve;
            *reserve = reserve.saturating_sub(device.energy);
            if device.users > 0 {
                self.add_extra(network, device.kind, false);
            }
        }
        for (index, medium) in device.slots.iter().enumerate() {
            for (key, _) in medium.iter().flat_map(Medium::contents) {
                self.holders.remove(key, Slot { device: id, index });
                self.journal.push(key);
            }
        }
        self.media_changed();
        let ids: Vec<TransferId> =
            self.transfers.iter().filter(|(_, t)| t.device == id).map(|(&tid, _)| tid).collect();
        let cancelled: Vec<(TransferId, Transfer)> = ids
            .into_iter()
            .filter_map(|tid| self.transfers.remove(&tid).map(|t| (tid, t)))
            .collect();
        for (_, transfer) in &cancelled {
            if let Some(peer) = transfer.peer.filter(|_| transfer.working()) {
                self.track(peer.device, false);
            }
        }
        self.flow_dirty |= !cancelled.is_empty();
        if matches!(device.kind, DeviceKind::Fabricator(_) | DeviceKind::Automate) {
            self.machine_removed(id);
        }
        let loose = if device.servers.is_empty() { Vec::new() } else { self.rack_removed(id, network) };
        let (media, servers) = if device.servers.is_empty() {
            (device.slots.into_iter().flatten().collect(), Vec::new())
        } else {
            let mut slots = device.slots.into_iter();
            let mut parts = device.parts.into_iter();
            let servers = device
                .servers
                .iter()
                .map(|server| {
                    let media: Vec<Option<Medium>> = slots.by_ref().take(SERVER_SLOT_MEDIA).collect();
                    let parts: Vec<Option<Part>> = parts.by_ref().take(COMPUTE_PARTS).collect();
                    server.map(|kind| RemovedServer {
                        kind,
                        media: media[..kind.media()].to_vec(),
                        parts: if kind == ServerKind::Compute { parts } else { Vec::new() },
                    })
                })
                .collect::<Vec<_>>();
            (Vec::new(), servers.into_iter().flatten().collect())
        };
        let programs = device.programs.into_iter().flatten().collect();
        Some(RemovedDevice { kind: device.kind, media, servers, programs, loose, cancelled })
    }

    pub fn device(&self, id: DeviceId) -> Option<&Device> {
        self.devices.get(&id)
    }

    pub fn device_at(&self, pos: Pos) -> Option<DeviceId> {
        self.occupied.get(&pos).copied()
    }

    pub fn devices(&self) -> impl Iterator<Item = (DeviceId, &Device)> {
        self.devices.iter().map(|(&id, device)| (id, device))
    }

    pub fn set_priority(&mut self, id: DeviceId, priority: i32) -> bool {
        let Some(device) = self.devices.get_mut(&id) else {
            return false;
        };
        device.priority = priority;
        self.media_changed();
        true
    }

    /// Met un support dans un emplacement libre. Le rend s'il ne peut pas y aller : emplacement
    /// pris ou absent, ou support que l'appareil n'accepte pas.
    pub fn insert_medium(&mut self, id: DeviceId, index: usize, medium: Medium) -> Result<(), Medium> {
        let balance = &self.balance;
        let device = self
            .devices
            .get_mut(&id)
            .filter(|device| balance.accepts(device.kind, medium.family()) && device.slot_usable(index));
        match device.and_then(|device| device.slots.get_mut(index)) {
            Some(slot @ None) => {
                for (key, _) in medium.contents() {
                    self.holders.add(key, Slot { device: id, index });
                    self.journal.push(key);
                }
                *slot = Some(medium);
                self.media_changed();
                Ok(())
            }
            _ => Err(medium),
        }
    }

    /// Glisse un serveur dans l'emplacement `index` d'une baie, avec ses supports à leur place.
    /// Le rend s'il ne peut pas y aller (pas une baie, emplacement pris, trop de supports, support
    /// refusé).
    pub fn insert_server(
        &mut self,
        id: DeviceId,
        index: usize,
        kind: ServerKind,
        media: Vec<Option<Medium>>,
    ) -> Result<(), (ServerKind, Vec<Option<Medium>>)> {
        let balance = &self.balance;
        let fits = self.devices.get(&id).is_some_and(|device| {
            device.servers.get(index).is_some_and(Option::is_none)
                && media.len() <= kind.media()
                && media.iter().flatten().all(|medium| balance.accepts(device.kind, medium.family()))
        });
        if !fits {
            return Err((kind, media));
        }
        let device = self.devices.get_mut(&id).expect("vérifié");
        let before = device.idle_power(balance);
        device.servers[index] = Some(kind);
        let after = device.idle_power(balance);
        for (offset, medium) in media.into_iter().enumerate() {
            let Some(medium) = medium else { continue };
            let slot = index * SERVER_SLOT_MEDIA + offset;
            for (key, _) in medium.contents() {
                self.holders.add(key, Slot { device: id, index: slot });
                self.journal.push(key);
            }
            device.slots[slot] = Some(medium);
        }
        self.adjust_idle(id, before, after);
        self.media_changed();
        Ok(())
    }

    /// La consommation au repos d'un appareil a changé (un serveur posé, un module) : la classe
    /// de pause de son réseau suit.
    fn adjust_idle(&mut self, id: DeviceId, before: u64, after: u64) {
        let Some(kind) = self.devices.get(&id).map(|device| device.kind) else { return };
        let Some((network, _)) = self.topology.place_of(id) else { return };
        let order = kind.pause_order();
        if let Some(class) = self.power[network].classes.iter_mut().find(|(class, _)| *class == order) {
            class.1 = class.1 - before + after;
        }
    }

    /// Sort le serveur de l'emplacement `index` d'une baie, avec ses supports ou ses pièces à
    /// leur place. Un serveur de calcul qui tient des commandes reste : il faut les annuler.
    pub fn take_server(&mut self, id: DeviceId, index: usize) -> Option<RemovedServer> {
        if self.server_has_orders(id, index) {
            return None;
        }
        let balance = &self.balance;
        let device = self.devices.get_mut(&id)?;
        let before = device.idle_power(balance);
        let kind = device.servers.get_mut(index)?.take()?;
        let after = device.idle_power(balance);
        let start = index * SERVER_SLOT_MEDIA;
        let media: Vec<Option<Medium>> = device.slots[start..start + kind.media()].iter_mut().map(Option::take).collect();
        let parts: Vec<Option<Part>> = if kind == ServerKind::Compute {
            device.parts[index * COMPUTE_PARTS..(index + 1) * COMPUTE_PARTS].iter_mut().map(Option::take).collect()
        } else {
            Vec::new()
        };
        for (offset, medium) in media.iter().enumerate() {
            for (key, _) in medium.iter().flat_map(Medium::contents) {
                self.holders.remove(key, Slot { device: id, index: start + offset });
                self.journal.push(key);
            }
        }
        // Un module onduleur emporte ce qui dépasse la réserve de la baie sans lui.
        let capacity = device.capacity(&self.balance);
        let lost = device.energy.saturating_sub(capacity);
        device.energy -= lost;
        if lost > 0
            && let Some((network, _)) = self.topology.place_of(id)
        {
            let reserve = &mut self.power[network].reserve;
            *reserve = reserve.saturating_sub(lost);
        }
        self.adjust_idle(id, before, after);
        self.media_changed();
        Some(RemovedServer { kind, media, parts })
    }

    /// Retire un support, avec son contenu.
    pub fn take_medium(&mut self, id: DeviceId, index: usize) -> Option<Medium> {
        let medium = self.devices.get_mut(&id)?.slots.get_mut(index)?.take()?;
        for (key, _) in medium.contents() {
            self.holders.remove(key, Slot { device: id, index });
            self.journal.push(key);
        }
        self.media_changed();
        Some(medium)
    }

    /// L'énergie qu'un autre mod pousse dans un appareil. Renvoie ce qui a été accepté.
    pub fn receive_energy(&mut self, id: DeviceId, amount: u64) -> u64 {
        let balance = &self.balance;
        let Some(device) = self.devices.get_mut(&id) else {
            return 0;
        };
        let capacity = device.capacity(balance);
        let accepted = amount.min(capacity.saturating_sub(device.energy));
        device.energy += accepted;
        if let Some((network, rank)) = self.topology.place_of(id) {
            let power = &mut self.power[network];
            power.reserve += accepted;
            power.cursor = power.cursor.min(rank);
        }
        accepted
    }

    fn media_changed(&mut self) {
        self.media_gen += 1;
        self.media_levels.iter_mut().for_each(|levels| *levels = None);
    }

    // --- Lecture --------------------------------------------------------------------------------

    /// Les réseaux. En mode [`Compute::Inline`], recalculés si le monde a changé ; en mode
    /// [`Compute::Threads`], ceux du dernier tick : l'état ne change qu'au tick.
    pub fn topology(&mut self) -> &Topology {
        self.refresh_for_reading();
        &self.topology
    }

    fn refresh_for_reading(&mut self) {
        if self.compute == Compute::Inline {
            self.refresh_topology();
        }
    }

    /// Change à chaque nouvelle topologie : la couche de jeu ne relit les voyants des câbles
    /// qu'à ce moment-là.
    pub fn topology_version(&self) -> u64 {
        self.topology_version
    }

    /// Le stock du réseau de cet appareil : la somme de ses supports. Toujours lisible, même
    /// sans énergie (spec 2).
    pub fn network_stock(&mut self, id: DeviceId) -> BTreeMap<ResourceKey, u128> {
        self.refresh_for_reading();
        let mut stock = BTreeMap::new();
        let Some(network) = self.topology.network_of(id) else {
            return stock;
        };
        for device in network.devices.iter().filter_map(|member| self.devices.get(member)) {
            for medium in device.slots.iter().flatten() {
                for (key, amount) in medium.contents() {
                    *stock.entry(key).or_insert(0) += amount;
                }
            }
        }
        if let Some(index) = self.topology.network_index(id) {
            self.shared_stock(index, &mut stock);
        }
        if let Some(view) = self.network_id_of(id).and_then(|network| self.remote_views.get(&network)) {
            for (&key, &amount) in view {
                *stock.entry(key).or_insert(0) += amount;
            }
        }
        stock
    }

    /// L'identifiant du réseau de cet appareil, porté par ses baies et ses PC.
    pub fn network_id_of(&self, id: DeviceId) -> Option<NetworkId> {
        self.topology.network_of(id)?.id
    }

    /// La borne Wi-Fi alimentée la plus proche de `pos` qui le couvre, dans le réseau `network`
    /// (spec 10). Pas d'atténuation par les murs : seule la distance compte.
    pub fn access_point_for(&self, network: NetworkId, pos: Pos) -> Option<DeviceId> {
        self.access_points
            .iter()
            .filter_map(|&id| {
                let device = self.devices.get(&id).filter(|device| device.powered)?;
                let DeviceKind::AccessPoint(tier) = device.kind else { return None };
                if self.network_id_of(id) != Some(network) {
                    return None;
                }
                let range = i64::from(self.balance.access_point_range[tier.index()]);
                let [dx, dy, dz] = [pos.x - device.pos.x, pos.y - device.pos.y, pos.z - device.pos.z].map(i64::from);
                let distance = dx * dx + dy * dy + dz * dz;
                (distance <= range * range).then_some((distance, id))
            })
            .min()
            .map(|(_, id)| id)
    }

    /// Prend jusqu'à `amount` FE sur la réserve du réseau de cet appareil (un chargeur, un PC
    /// qui recharge un smartphone). Rien si l'appareil est sans énergie. Renvoie ce qui est pris.
    pub fn draw_energy(&mut self, id: DeviceId, amount: u64) -> u64 {
        if !self.devices.get(&id).is_some_and(|device| device.powered) {
            return 0;
        }
        let Some((network, _)) = self.topology.place_of(id) else { return 0 };
        self.draw_from(network, amount)
    }

    /// Prend jusqu'à `amount` FE sur la réserve d'un réseau ; renvoie ce qui est pris.
    pub(crate) fn draw_from(&mut self, network: usize, amount: u64) -> u64 {
        let power = &mut self.power[network];
        let mut bill = amount.min(power.reserve);
        let drawn = bill;
        power.reserve -= bill;
        // Comme la facture du tick : sur les tampons, dans l'ordre des appareils.
        let members = &self.topology.networks()[network].devices;
        while bill > 0 && power.cursor < members.len() {
            match self.devices.get_mut(&members[power.cursor]) {
                Some(device) if device.energy > 0 => {
                    let paid = device.energy.min(bill);
                    device.energy -= paid;
                    bill -= paid;
                    if device.energy == 0 {
                        power.cursor += 1;
                    }
                }
                _ => power.cursor += 1,
            }
        }
        debug_assert_eq!(bill, 0, "la réserve suit la somme des tampons");
        drawn
    }

    /// Réserve d'énergie du réseau de cet appareil, en FE.
    pub fn network_energy(&mut self, id: DeviceId) -> u64 {
        self.refresh_for_reading();
        self.topology.place_of(id).map_or(0, |(network, _)| self.power[network].reserve)
    }

    /// Combien d'objets `key` le réseau de cet appareil contient. Ne parcourt que les supports
    /// qui ont ce type.
    pub fn network_amount(&self, id: DeviceId, key: ResourceKey) -> u128 {
        let Some(network) = self.topology.network_index(id) else { return 0 };
        let own: u128 = self
            .holders
            .of(key)
            .filter(|slot| self.topology.network_index(slot.device) == Some(network))
            .filter_map(|slot| self.devices.get(&slot.device)?.slots.get(slot.index)?.as_ref())
            .map(|medium| medium.amount(key))
            .sum();
        let remote = self
            .network_id_of(id)
            .and_then(|network| self.remote_views.get(&network))
            .and_then(|view| view.get(&key).copied())
            .unwrap_or(0);
        own + self.shared_amount(network, key) + remote
    }

    /// Ce que les supports alimentés du réseau de cet appareil gardent de cet objet : ni les
    /// amis, ni l'autre dimension.
    pub fn own_amount(&self, id: DeviceId, key: ResourceKey) -> u128 {
        self.topology.network_index(id).map_or(0, |network| self.amount_own(network, key))
    }

    /// Le stock propre du réseau de cet appareil, sur ses supports alimentés.
    pub fn own_stock(&self, id: DeviceId) -> BTreeMap<ResourceKey, u128> {
        let mut stock = BTreeMap::new();
        let Some(network) = self.topology.network_index(id) else { return stock };
        for &member in &self.topology.networks()[network].devices {
            let Some(device) = self.devices.get(&member).filter(|device| device.powered) else { continue };
            for medium in device.slots.iter().flatten() {
                for (key, amount) in medium.contents() {
                    *stock.entry(key).or_insert(0) += amount;
                }
            }
        }
        stock
    }

    /// Un appareil du réseau qui porte cet identifiant : pour viser un réseau de loin.
    pub fn device_of_network(&self, network: NetworkId) -> Option<DeviceId> {
        let index = self.network_index_of_id(network)?;
        self.topology.networks()[index].devices.first().copied()
    }

    /// Sort jusqu'à `max` objets `key` des supports du réseau `network` (pas de ses amis).
    pub fn withdraw_from(&mut self, network: NetworkId, key: ResourceKey, max: u128) -> u128 {
        let Some(index) = self.network_index_of_id(network) else { return 0 };
        self.extract_own(index, key, max)
    }

    /// Ce que le réseau `network` voit d'un réseau d'une autre dimension (antenne satellite).
    /// Les terminaux reçoivent les écarts.
    pub fn set_remote_view(&mut self, network: NetworkId, view: BTreeMap<ResourceKey, u128>) {
        let old = self.remote_views.remove(&network).unwrap_or_default();
        for key in old.keys().chain(view.keys()) {
            if old.get(key) != view.get(key) {
                self.journal.push(*key);
            }
        }
        if !view.is_empty() {
            self.remote_views.insert(network, view);
        }
    }

    /// Change quelques quantités de la vue d'un réseau d'une autre dimension.
    pub fn update_remote_view(&mut self, network: NetworkId, changes: &[(ResourceKey, u128)]) {
        let view = self.remote_views.entry(network).or_default();
        for &(key, amount) in changes {
            let before = if amount == 0 { view.remove(&key) } else { view.insert(key, amount) };
            if before != Some(amount) && !(before.is_none() && amount == 0) {
                self.journal.push(key);
            }
        }
    }

    /// Le réseau de cet appareil a-t-il une antenne satellite alimentée et un serveur réseau ?
    pub fn has_satellite(&self, id: DeviceId) -> bool {
        let Some(network) = self.topology.network_index(id) else { return false };
        self.has_network_server(network)
            && self.topology.networks()[network]
                .devices
                .iter()
                .any(|member| self.devices.get(member).is_some_and(|device| device.kind == DeviceKind::Satellite && device.powered))
    }

    /// Les antennes du réseau de cet appareil sont liées, ou non : elles consomment alors
    /// pleinement (spec 13).
    pub fn set_satellites_linked(&mut self, id: DeviceId, linked: bool) {
        let Some(network) = self.topology.network_index(id) else { return };
        let antennas: Vec<DeviceId> = self.topology.networks()[network]
            .devices
            .iter()
            .copied()
            .filter(|member| self.devices.get(member).is_some_and(|device| device.kind == DeviceKind::Satellite && device.linked != linked))
            .collect();
        for antenna in antennas {
            let balance = &self.balance;
            let device = self.devices.get_mut(&antenna).expect("listée");
            let before = device.idle_power(balance);
            device.linked = linked;
            let after = device.idle_power(balance);
            let order = device.kind.pause_order();
            if let Some(class) = self.power[network].classes.iter_mut().find(|(class, _)| *class == order) {
                class.1 = class.1 - before + after;
            }
        }
    }

    /// Ce que le réseau peut sortir de cet objet maintenant, sur ses propres supports alimentés.
    fn amount_own(&self, network: usize, key: ResourceKey) -> u128 {
        self.holders
            .of(key)
            .filter(|slot| self.topology.network_index(slot.device) == Some(network))
            .filter_map(|slot| {
                let device = self.devices.get(&slot.device).filter(|device| device.powered)?;
                Some(device.slots.get(slot.index)?.as_ref()?.amount(key))
            })
            .sum()
    }

    /// Sort jusqu'à `max` objets `key` des supports du réseau, selon les règles de sortie
    /// (spec 5.2).
    fn extract_own(&mut self, network: usize, key: ResourceKey, max: u128) -> u128 {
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

    /// Où en est le journal du stock maintenant.
    pub fn stock_cursor(&self) -> StockCursor {
        StockCursor { epoch: self.stock_epoch, seq: self.journal_start + self.journal.len() as u64 }
    }

    /// Les types dont la quantité a changé depuis `since`, sans doublon. `None` quand l'écart
    /// est perdu (les réseaux ont changé, ou le journal a été vidé) : il faut relire tout le stock.
    pub fn stock_changes(&self, since: StockCursor) -> Option<Vec<ResourceKey>> {
        if since.epoch != self.stock_epoch || since.seq < self.journal_start {
            return None;
        }
        let from = usize::try_from(since.seq - self.journal_start).ok()?;
        let mut keys: Vec<ResourceKey> = self.journal.get(from..)?.to_vec();
        keys.sort_unstable();
        keys.dedup();
        Some(keys)
    }

    /// Oublie le journal avant `keep` (le plus ancien curseur encore lu), ou tout s'il n'y a
    /// plus de lecteur.
    pub fn trim_stock_journal(&mut self, keep: Option<StockCursor>) {
        let upto = match keep {
            Some(cursor) if cursor.epoch == self.stock_epoch => cursor.seq.max(self.journal_start),
            _ => self.journal_start + self.journal.len() as u64,
        };
        let drop = usize::try_from(upto - self.journal_start).unwrap_or(usize::MAX).min(self.journal.len());
        self.journal.drain(..drop);
        self.journal_start += drop as u64;
    }

    // --- Terminal -------------------------------------------------------------------------------

    /// Ce qu'une machine peut encore déplacer tout de suite, en objets : une pile d'avance au
    /// plus, qui se recharge à sa vitesse (spec 10 : un terminal n'a pas de latence, mais garde
    /// la cadence de sa machine). `None` si l'appareil n'est pas une machine alimentée et reliée.
    fn burst_items(&mut self, id: DeviceId) -> Option<(usize, u64)> {
        let ticks = self.ticks;
        let network = self.topology.network_index(id)?;
        let device = self.devices.get_mut(&id)?;
        let machine = self.balance.machine(device.kind)?;
        if !device.powered {
            return None;
        }
        let elapsed = ticks.saturating_sub(device.burst_tick);
        device.burst = (device.burst + elapsed.saturating_mul(machine.speed)).min(FULL_BURST);
        device.burst_tick = ticks;
        Some((network, device.burst / TICKS_PER_SECOND))
    }

    fn spend_burst(&mut self, id: DeviceId, items: u128) {
        if let Some(device) = self.devices.get_mut(&id) {
            let cost = u64::try_from(items).unwrap_or(u64::MAX).saturating_mul(TICKS_PER_SECOND);
            device.burst = device.burst.saturating_sub(cost);
        }
    }

    /// Retire tout de suite jusqu'à `max` objets `key` du réseau, par la machine `id` (un PC),
    /// selon les règles de sortie (spec 5.2). Renvoie ce qui est sorti : l'appelant le remet au
    /// joueur, et doit donc ne demander que ce que le joueur peut recevoir.
    pub fn take_now(&mut self, id: DeviceId, key: ResourceKey, max: u128) -> u128 {
        let Some((network, burst)) = self.burst_items(id) else { return 0 };
        let mut left = max.min(u128::from(burst));
        let mut taken = 0;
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
            taken += got;
        }
        // Ce qui manque se prend chez les amis qui le partagent.
        if left > 0 {
            taken += self.take_shared(network, key, left);
        }
        if taken > 0 {
            self.journal.push(key);
            self.spend_burst(id, taken);
        }
        taken
    }

    /// Range jusqu'à `amount` objets `key` dans le réseau de l'appareil `id`, sans cadence (pour
    /// l'interface des autres mods). Rien sans énergie.
    pub fn deposit(&mut self, id: DeviceId, key: ResourceKey, amount: u128) -> u128 {
        let Some(network) = self.topology.network_index(id) else { return 0 };
        if !self.devices.get(&id).is_some_and(|device| device.powered) {
            return 0;
        }
        self.store(network, key, amount)
    }

    /// Sort jusqu'à `max` objets `key` du réseau de l'appareil `id`, sans cadence : de ses
    /// supports, puis de ce que ses amis partagent. Rien sans énergie.
    pub fn withdraw(&mut self, id: DeviceId, key: ResourceKey, max: u128) -> u128 {
        let Some(network) = self.topology.network_index(id) else { return 0 };
        if !self.devices.get(&id).is_some_and(|device| device.powered) {
            return 0;
        }
        let own = self.extract_own(network, key, max);
        if own < max { own + self.take_shared(network, key, max - own) } else { own }
    }

    /// Range tout de suite jusqu'à `amount` objets `key` dans le réseau, par la machine `id`,
    /// selon les règles d'entrée (spec 5.2). Renvoie ce qui est entré : le reste reste au joueur.
    pub fn put_now(&mut self, id: DeviceId, key: ResourceKey, amount: u128) -> u128 {
        let Some((network, burst)) = self.burst_items(id) else { return 0 };
        let stored = self.store(network, key, amount.min(u128::from(burst)));
        self.spend_burst(id, stored);
        stored
    }

    /// Rend au réseau de la machine `id` des objets sortis par [`take_now`](Self::take_now) que
    /// le joueur n'a pas pu recevoir, sans compter la cadence. Renvoie ce qui est rentré.
    pub fn put_back(&mut self, id: DeviceId, key: ResourceKey, amount: u128) -> u128 {
        let Some(network) = self.topology.network_index(id) else { return 0 };
        self.store(network, key, amount)
    }

    /// Range des objets dans un réseau selon les règles d'entrée (spec 5.2) ; ce qui n'y tient
    /// pas va chez les amis qui ouvrent cet objet en écriture.
    fn store(&mut self, network: usize, key: ResourceKey, amount: u128) -> u128 {
        let stored = self.store_own(network, key, amount);
        if stored < amount { stored + self.store_shared(network, key, amount - stored) } else { stored }
    }

    /// Range des objets sur les supports du réseau, selon les règles d'entrée (spec 5.2).
    fn store_own(&mut self, network: usize, key: ResourceKey, amount: u128) -> u128 {
        let mut left = amount;
        let mut stored = 0;
        while left > 0 {
            let Some(slot) = self.import_target(network, key) else { break };
            let balance = &self.balance;
            let medium = self.devices.get_mut(&slot.device).and_then(|d| d.slots[slot.index].as_mut()).expect("support choisi");
            let held = medium.amount(key) > 0;
            let got = medium.insert(balance, key, left);
            if !held && got > 0 {
                self.holders.add(key, slot);
            }
            if got == 0 {
                break;
            }
            left -= got;
            stored += got;
        }
        if stored > 0 {
            self.journal.push(key);
        }
        stored
    }

    // --- Ports --------------------------------------------------------------------------------------

    /// Pose un port tourné vers `face` (le côté de l'inventaire qu'il regarde). Pour un autre
    /// appareil, `face` est ignoré.
    pub fn place_port(&mut self, pos: Pos, kind: DeviceKind, face: Side) -> Result<DeviceId, PlaceError> {
        let id = self.place_device(pos, kind)?;
        self.set_port(id, face, PortFilter::default());
        // Un automate regarde sa machine comme un port son inventaire.
        if let Some(config) = self.devices.get_mut(&id).and_then(|device| device.automate.as_mut()) {
            config.face = face;
        }
        Ok(id)
    }

    /// Un port de sortie qui commande, ou non, ce qui manque dans le réseau pour remplir son
    /// inventaire (spec 9.1). Faux si `id` n'est pas un port de sortie.
    pub fn set_port_auto_order(&mut self, id: DeviceId, auto_order: bool) -> bool {
        let Some(device) = self.devices.get_mut(&id).filter(|device| matches!(device.kind, DeviceKind::ExportPort(_))) else { return false };
        let Some(port) = device.port.as_mut() else { return false };
        port.auto_order = auto_order;
        port.due = 0;
        let plan = if auto_order { None } else { port.plan.take() };
        if let Some(plan) = plan {
            self.forget_plan(plan);
        }
        true
    }

    /// Avec le mode sauvegardé d'un port de sortie.
    pub(crate) fn restore_port_auto_order(&mut self, id: DeviceId, auto_order: bool) {
        if let Some(port) = self.devices.get_mut(&id).and_then(|device| device.port.as_mut()) {
            port.auto_order = auto_order;
        }
    }

    /// Change le côté ou le filtre d'un port. Son travail en cours s'arrête ; il en cherche un
    /// autre au tick suivant. Faux si `id` n'est pas un port.
    pub fn set_port(&mut self, id: DeviceId, face: Side, filter: PortFilter) -> bool {
        let Some(port) = self.devices.get_mut(&id).and_then(|device| device.port.as_mut()) else { return false };
        port.configure(face, filter);
        port.due = 0;
        port.delay = 1;
        port.next_export = 0;
        if let Some(transfer) = port.transfer.take() {
            self.cancel(transfer);
        }
        true
    }

    /// L'inventaire que regarde un port, tel que la couche de jeu le nomme ; `None` quand il
    /// n'y en a pas (rien devant le port, ou pas un inventaire).
    pub fn set_port_target(&mut self, id: DeviceId, target: Option<ExternalId>) {
        let Some(port) = self.devices.get_mut(&id).and_then(|device| device.port.as_mut()) else { return };
        if port.target == target {
            return;
        }
        port.target = target;
        port.due = 0;
        port.delay = 1;
        if let Some(transfer) = port.transfer.take() {
            self.cancel(transfer);
        }
    }

    /// Les ports cherchent du travail (spec 9.1). Un port sans transfert regarde son inventaire à
    /// sa cadence, qui ralentit jusqu'à une fois par seconde tant qu'il ne trouve rien. Un
    /// transfert bloqué (inventaire vide ou plein, réseau plein ou vide) s'arrête, et le port
    /// attend : il ne garde jamais une part de bande passante pour rien.
    fn run_ports(&mut self, externals: &mut dyn Externals) {
        let now = self.ticks;
        let ids: Vec<DeviceId> = self.ports.iter().copied().collect();
        for id in ids {
            let Some(device) = self.devices.get(&id) else { continue };
            let (kind, powered) = (device.kind, device.powered);
            let Some(port) = device.port.as_deref() else { continue };
            // Coupé par un planificateur : son transfert s'arrête, rien ne se perd (ce qui n'a
            // pas bougé reste à sa source).
            if port.paused {
                if let Some(transfer) = port.transfer {
                    self.cancel(transfer);
                    self.port_mut(id).transfer = None;
                }
                continue;
            }
            let Some(target) = port.target else { continue };
            if let Some(transfer) = port.transfer {
                match self.transfers.get(&transfer).map(|t| t.blocked) {
                    // Fini : il cherche la suite tout de suite.
                    None => self.port_mut(id).transfer = None,
                    Some(Some(Blocked::NoRoom | Blocked::NothingToMove)) => {
                        self.cancel(transfer);
                        let port = self.port_mut(id);
                        port.transfer = None;
                        port.due = now + port.delay;
                        port.delay = (port.delay * 2).min(TICKS_PER_SECOND);
                        continue;
                    }
                    // Au travail, ou en attente d'énergie ou de sa part : il continue.
                    Some(_) => continue,
                }
            }
            let port = self.port_mut(id);
            if port.due > now || !powered {
                continue;
            }
            // La commande demandée à une recherche précédente part si son plan est prêt.
            if let Some(plan) = port.plan {
                match self.plan_status(plan) {
                    Some(PlanStatus::Computing) => {}
                    Some(PlanStatus::Done(crate::craft::PlanOutcome::Ready(_))) => {
                        let _ = self.launch(plan);
                        self.forget_plan(plan);
                        self.port_mut(id).plan = None;
                    }
                    _ => {
                        self.forget_plan(plan);
                        self.port_mut(id).plan = None;
                    }
                }
            }
            let started = match kind {
                DeviceKind::ImportPort(_) => self.find_import(id, target, externals),
                DeviceKind::ExportPort(_) => self.find_export(id, target, externals),
                _ => None,
            };
            let port = self.port_mut(id);
            match started {
                Some(transfer) => {
                    port.transfer = Some(transfer);
                    port.delay = 1;
                }
                None => {
                    port.due = now + port.delay;
                    port.delay = (port.delay * 2).min(TICKS_PER_SECOND);
                }
            }
        }
    }

    fn port_mut(&mut self, id: DeviceId) -> &mut Port {
        self.devices.get_mut(&id).and_then(|device| device.port.as_deref_mut()).expect("port listé")
    }

    /// Un port d'entrée prend le premier objet offert que le réseau peut ranger, en entier.
    fn find_import(&mut self, id: DeviceId, target: ExternalId, externals: &mut dyn Externals) -> Option<TransferId> {
        let network = self.topology.network_index(id)?;
        let filter = self.devices.get(&id)?.port.as_ref()?.filter().clone();
        for (key, amount) in externals.offered(target, &filter) {
            if amount > 0 && (self.import_target(network, key).is_some() || self.shared_target(network, key).is_some()) {
                return self.start(Direction::Import, id, target, key, amount);
            }
        }
        None
    }

    /// Un port de sortie pousse, à tour de rôle, les objets de ses cases que le réseau a et
    /// que l'inventaire peut recevoir. S'il commande ce qui manque, un objet absent du réseau et
    /// qui tient dans l'inventaire est commandé (une pile au plus), sauf si une commande de cet
    /// objet tourne déjà.
    fn find_export(&mut self, id: DeviceId, target: ExternalId, externals: &mut dyn Externals) -> Option<TransferId> {
        let port = self.devices.get(&id)?.port.as_ref()?;
        // Les objets exacts de ses cases, puis ceux de leurs mods ou de leurs tags. Seuls les
        // exacts se commandent : un mod entier ne se commande pas.
        let mut keys = port.filter().exact_keys();
        let exact = keys.len();
        for &key in &port.candidates {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        if keys.is_empty() {
            return None;
        }
        let first = port.next_export;
        let auto_order = port.auto_order && port.plan.is_none();
        let mut ordered = false;
        for offset in 0..keys.len() {
            let index = (first + offset) % keys.len();
            let key = keys[index];
            let stock = self.network_amount(id, key);
            if stock == 0 {
                if index < exact && auto_order && !ordered && !self.order_running(id, key) {
                    let room = externals.space(target, key, 64);
                    if room > 0
                        && let Some(plan) = self.request_plan(id, key, room)
                    {
                        self.port_mut(id).plan = Some(plan);
                        ordered = true;
                    }
                }
                continue;
            }
            let room = externals.space(target, key, stock);
            if room == 0 {
                continue;
            }
            self.port_mut(id).next_export = index + 1;
            return self.start(Direction::Export, id, target, key, room);
        }
        None
    }

    /// Les objets connus qui répondent aux cases « mod » ou « tag » d'un port de sortie : il les
    /// pousse à tour de rôle, après ses objets exacts (spec 9.1).
    pub fn set_port_candidates(&mut self, id: DeviceId, keys: Vec<ResourceKey>) {
        if let Some(port) = self.devices.get_mut(&id).and_then(|device| device.port.as_mut()) {
            port.candidates = keys;
        }
    }

    // --- Transferts ------------------------------------------------------------------------------

    /// Demande de faire entrer `amount` objets `key` de l'inventaire `external` dans le réseau,
    /// par la machine `device`. `None` si `device` n'est pas une machine (une baie).
    pub fn import(&mut self, device: DeviceId, external: ExternalId, key: ResourceKey, amount: u128) -> Option<TransferId> {
        self.start(Direction::Import, device, external, key, amount)
    }

    /// Demande de faire sortir `amount` objets `key` du réseau vers l'inventaire `external`, par
    /// la machine `device`. `None` si `device` n'est pas une machine (une baie).
    pub fn export(&mut self, device: DeviceId, external: ExternalId, key: ResourceKey, amount: u128) -> Option<TransferId> {
        self.start(Direction::Export, device, external, key, amount)
    }

    /// Annule un transfert. Ce qui a déjà bougé reste à destination ; le reste n'a pas quitté sa
    /// source.
    pub fn cancel(&mut self, id: TransferId) -> Option<Transfer> {
        let transfer = self.transfers.remove(&id)?;
        if let Some(peer) = transfer.peer.filter(|_| transfer.working()) {
            self.track(transfer.device, false);
            self.track(peer.device, false);
            self.flow_dirty = true;
        }
        Some(transfer)
    }

    pub fn transfer(&self, id: TransferId) -> Option<&Transfer> {
        self.transfers.get(&id)
    }

    pub fn transfers(&self) -> impl Iterator<Item = (TransferId, &Transfer)> {
        self.transfers.iter().map(|(&id, transfer)| (id, transfer))
    }

    fn start(&mut self, direction: Direction, device: DeviceId, external: ExternalId, key: ResourceKey, amount: u128) -> Option<TransferId> {
        let machine = self.balance.machine(self.devices.get(&device)?.kind)?;
        if amount == 0 {
            return None;
        }
        let id = TransferId(self.next_transfer);
        self.next_transfer += 1;
        let transfer = Transfer {
            direction,
            device,
            external,
            key,
            remaining: amount,
            moved: 0,
            blocked: None,
            bandwidth: None,
            machine,
            credit: 0,
            peer: None,
            planned: 0,
        };
        self.transfers.insert(id, transfer);
        Some(id)
    }

    // --- Tick -------------------------------------------------------------------------------------

    /// Un tick serveur : topologie, énergie, choix des supports, partage de la bande passante,
    /// puis déplacements dans l'ordre des transferts.
    pub fn tick(&mut self, externals: &mut dyn Externals) -> TickReport {
        self.ticks += 1;
        self.plans_left = PLANS_PER_TICK;
        self.refresh_topology();
        self.fill_creative();
        self.update_power();
        self.run_heat();
        self.refresh_links();
        self.run_ports(externals);
        self.plan_waiting(externals);
        let mut orders = TickReport::default();
        self.run_schedulers();
        self.run_orders(externals, &mut orders);
        self.check_lots();
        self.refresh_flow();
        let mut report = self.move_items(externals);
        let pulled = self.run_machine_lots(externals);
        report.orders_changed = self.run_lots() || pulled || orders.orders_changed || !orders.orders_done.is_empty();
        self.tidy_links();
        report.orders_done = orders.orders_done;
        report
    }

    /// Applique une topologie calculée, et en lance une nouvelle si le monde a changé.
    fn refresh_topology(&mut self) {
        if self.topology_job.as_ref().is_some_and(Job::is_ready) {
            let job = self.topology_job.take().expect("vérifié à l'instant");
            self.install_topology(job.wait());
        }
        if !self.topology_dirty || self.topology_job.is_some() {
            return;
        }
        self.topology_dirty = false;
        self.times.topology_runs += 1;
        let views: Vec<(DeviceId, DeviceView)> = self
            .devices
            .iter()
            .map(|(&id, device)| (id, DeviceView { pos: device.pos, kind: device.kind, network_id: device.network_id }))
            .collect();
        let mut next_network = self.next_network;
        if self.compute.threads_topology(views.len() + self.cables.len()) {
            let (cables, balance) = (self.cables.clone(), self.balance.clone());
            self.topology_job = Some(Job::spawn(move || {
                let clock = Instant::now();
                let topology = Topology::compute(&cables, &views, &balance, &mut next_network);
                (topology, next_network, clock.elapsed())
            }));
        } else {
            let clock = Instant::now();
            let topology = Topology::compute(&self.cables, &views, &self.balance, &mut next_network);
            self.install_topology((topology, next_network, clock.elapsed()));
        }
    }

    fn install_topology(&mut self, (topology, next_network, time): TopologyResult) {
        self.times.topology = time;
        self.next_network = next_network;
        for (&id, device) in self.devices.iter_mut() {
            if device.kind.anchor_rank().is_some()
                && let Some((network, _)) = topology.place_of(id)
            {
                device.network_id = topology.networks()[network].id;
            }
        }
        self.power = self.network_power(&topology);
        self.media_levels = vec![None; topology.networks().len()];
        self.topology = Arc::new(topology);
        self.topology_version += 1;
        self.stock_epoch += 1;
        self.journal_start += self.journal.len() as u64;
        self.journal.clear();
        self.media_gen += 1;
        self.flow_dirty = true;
    }

    /// La réserve de chaque réseau de `topology` (somme des tampons) et la consommation de ses
    /// classes de pause.
    fn network_power(&self, topology: &Topology) -> Vec<NetworkPower> {
        let mut sums: Vec<(u64, BTreeMap<u8, (u64, u64)>)> = vec![(0, BTreeMap::new()); topology.networks().len()];
        for (&id, device) in &self.devices {
            let Some((network, _)) = topology.place_of(id) else { continue };
            let (reserve, classes) = &mut sums[network];
            *reserve += device.energy;
            let use_of = self.balance.power(device.kind);
            let class = classes.entry(device.kind.pause_order()).or_insert((0, 0));
            class.0 += device.idle_power(&self.balance);
            if device.users > 0 {
                class.1 += use_of.active.saturating_sub(use_of.idle);
            }
        }
        sums.into_iter()
            .map(|(reserve, classes)| {
                let mut power = NetworkPower { reserve, ..NetworkPower::default() };
                (power.classes, power.extra) =
                    classes.into_iter().rev().map(|(order, (idle, extra))| ((order, idle), extra)).unzip();
                power
            })
            .collect()
    }

    /// Chaque réseau paie la consommation de ses appareils sur sa réserve commune. Si elle ne
    /// suffit pas, les appareils se mettent en pause par classe, ports d'abord (spec 2). Un
    /// appareil est actif s'il a servi un transfert au tick précédent.
    /// Les onduleurs créatifs remettent leur tampon à plein : la réserve de leur réseau ne
    /// baisse jamais. Hors réseau (topologie pas encore calculée), le tampon compte au calcul.
    fn fill_creative(&mut self) {
        for &id in &self.creative {
            let Some(device) = self.devices.get_mut(&id) else { continue };
            let added = CREATIVE_ENERGY.saturating_sub(device.energy);
            if added == 0 {
                continue;
            }
            device.energy += added;
            if let Some((network, rank)) = self.topology.place_of(id) {
                let power = &mut self.power[network];
                power.reserve += added;
                power.cursor = power.cursor.min(rank);
            }
        }
    }

    fn update_power(&mut self) {
        debug_assert!(self.extras_match(), "surcoûts actifs tenus à jour");
        let topology = &self.topology;
        let devices = &mut self.devices;
        // Réseaux dont la classe coupée a changé : (réseau, classe coupée).
        let mut switched: Vec<(usize, Option<u8>)> = Vec::new();
        for (index, power) in self.power.iter_mut().enumerate() {
            // Sert d'abord les classes qui se mettent en pause en dernier.
            let mut reserve = power.reserve;
            let mut bill = 0;
            let mut cutoff = None;
            for (&(order, idle), &extra) in power.classes.iter().zip(&power.extra) {
                let need = idle + extra;
                if need <= reserve {
                    reserve -= need;
                    bill += need;
                } else {
                    cutoff = Some(order);
                    break;
                }
            }
            let members = &topology.networks()[index].devices;
            power.reserve -= bill;
            while bill > 0 && power.cursor < members.len() {
                match devices.get_mut(&members[power.cursor]) {
                    Some(device) if device.energy > 0 => {
                        let paid = device.energy.min(bill);
                        device.energy -= paid;
                        bill -= paid;
                        if device.energy == 0 {
                            power.cursor += 1;
                        }
                    }
                    _ => power.cursor += 1,
                }
            }
            debug_assert_eq!(bill, 0, "la réserve suit la somme des tampons");
            if power.cutoff != Some(cutoff) {
                power.cutoff = Some(cutoff);
                switched.push((index, cutoff));
            }
        }
        // Peu d'appareils concernés : un par un ; beaucoup (après un recalcul de topologie) : un
        // seul parcours de tous les appareils.
        let concerned: usize = switched.iter().map(|&(index, _)| topology.networks()[index].devices.len()).sum();
        let powered = |kind: DeviceKind, cutoff: Option<u8>| cutoff.is_none_or(|cut| kind.pause_order() > cut);
        if concerned > 1_024 {
            let mut cutoffs: Vec<Option<Option<u8>>> = vec![None; topology.networks().len()];
            for &(index, cutoff) in &switched {
                cutoffs[index] = Some(cutoff);
            }
            for (&id, device) in devices.iter_mut() {
                if let Some(cutoff) = topology.place_of(id).and_then(|(index, _)| cutoffs[index]) {
                    device.powered = powered(device.kind, cutoff) && !device.overheated;
                }
            }
        } else {
            for (index, cutoff) in switched {
                for member in &topology.networks()[index].devices {
                    if let Some(device) = devices.get_mut(member) {
                        device.powered = powered(device.kind, cutoff) && !device.overheated;
                    }
                }
            }
        }
    }

    /// Choisit un support pour les transferts qui n'en ont pas ou plus (nouveaux, bloqués), et
    /// revoit le choix de quelques autres après un changement de supports.
    fn plan_waiting(&mut self, externals: &mut dyn Externals) {
        let mut replans = 0;
        let media_gen = self.media_gen;
        let waiting: Vec<TransferId> = self
            .transfers
            .iter()
            .filter(|(_, t)| {
                if !t.working() {
                    return true;
                }
                let stale = t.planned != media_gen && replans < REPLANS_PER_TICK;
                replans += usize::from(stale);
                stale
            })
            .map(|(&id, _)| id)
            .take(self.plans_left)
            .collect();
        for id in waiting {
            self.replan(id, externals);
        }
    }

    /// Choisit le support d'un transfert et note s'il travaille ou pourquoi il est bloqué.
    ///
    /// Compte dans le budget du tick : sans budget, le transfert garde son état et réessaie au
    /// tick suivant. Renvoie vrai s'il a un support valable.
    fn replan(&mut self, id: TransferId, externals: &mut dyn Externals) -> bool {
        if self.plans_left == 0 {
            return false;
        }
        self.plans_left -= 1;
        let choice = self.choose(id, externals);
        let media_gen = self.media_gen;
        let transfer = self.transfers.get_mut(&id).expect("transfert listé");
        let machine = transfer.device;
        let old = transfer.peer.filter(|_| transfer.working()).map(|peer| peer.device);
        let new = match choice {
            Ok(slot) => {
                if old.is_none() {
                    transfer.bandwidth = None;
                }
                transfer.peer = Some(slot);
                transfer.blocked = None;
                transfer.planned = media_gen;
                Some(slot.device)
            }
            Err(blocked) => {
                transfer.peer = None;
                transfer.blocked = Some(blocked);
                transfer.bandwidth = None;
                None
            }
        };
        if old != new {
            self.flow_dirty = true;
            match (old, new) {
                (None, Some(_)) => self.track(machine, true),
                (Some(_), None) => self.track(machine, false),
                _ => {}
            }
            if let Some(old) = old {
                self.track(old, false);
            }
            if let Some(new) = new {
                self.track(new, true);
            }
        }
        new.is_some()
    }

    /// Un transfert au travail de plus (`true`) ou de moins sur cet appareil. Quand il devient
    /// actif ou cesse de l'être, le surcoût de son réseau change.
    fn track(&mut self, id: DeviceId, more: bool) {
        let Some(device) = self.devices.get_mut(&id) else { return };
        let before = device.users;
        device.users = if more { before + 1 } else { before - 1 };
        let kind = device.kind;
        if (before == 0) != (device.users == 0)
            && let Some((network, _)) = self.topology.place_of(id)
        {
            self.add_extra(network, kind, more);
        }
    }

    fn add_extra(&mut self, network: usize, kind: DeviceKind, more: bool) {
        let use_of = self.balance.power(kind);
        let delta = use_of.active.saturating_sub(use_of.idle);
        let power = &mut self.power[network];
        if let Some(class) = power.classes.iter().position(|&(order, _)| order == kind.pause_order()) {
            let extra = &mut power.extra[class];
            *extra = if more { *extra + delta } else { *extra - delta };
        }
    }

    /// Vérification (tests) : les surcoûts tenus à jour égalent ceux qu'on recalculerait depuis
    /// les transferts au travail.
    fn extras_match(&self) -> bool {
        let mut users: HashMap<DeviceId, u32> = HashMap::new();
        for transfer in self.transfers.values().filter(|t| t.working()) {
            *users.entry(transfer.device).or_insert(0) += 1;
            *users.entry(transfer.peer.expect("au travail").device).or_insert(0) += 1;
        }
        for (_, machine, rack, _) in self.lot_work() {
            *users.entry(machine).or_insert(0) += 1;
            *users.entry(rack).or_insert(0) += 1;
        }
        let counts_match = self
            .devices
            .iter()
            .all(|(id, device)| device.users == users.get(id).copied().unwrap_or(0));
        let mut extra: Vec<Vec<u64>> = self.power.iter().map(|power| vec![0; power.classes.len()]).collect();
        for (&id, device) in self.devices.iter().filter(|(_, device)| device.users > 0) {
            if let Some((network, _)) = self.topology.place_of(id) {
                let class = self.power[network].classes.iter().position(|&(order, _)| order == device.kind.pause_order());
                let use_of = self.balance.power(device.kind);
                extra[network][class.expect("classe présente")] += use_of.active.saturating_sub(use_of.idle);
            }
        }
        counts_match && self.power.iter().zip(&extra).all(|(power, extra)| &power.extra == extra)
    }

    fn choose(&mut self, id: TransferId, externals: &mut dyn Externals) -> Result<Slot, Blocked> {
        let transfer = &self.transfers[&id];
        let (direction, device, external, key) = (transfer.direction, transfer.device, transfer.external, transfer.key);
        if !self.devices.get(&device).is_some_and(|entry| entry.powered) {
            return Err(Blocked::Unpowered);
        }
        let network = self.topology.network_index(device).ok_or(Blocked::Unpowered)?;
        match direction {
            Direction::Import => {
                if externals.available(external, key, 1) == 0 {
                    return Err(Blocked::NothingToMove);
                }
                // Plein chez soi : chez un ami qui ouvre cet objet en écriture (spec 11.3).
                match self.import_target(network, key) {
                    Some(slot) => Ok(slot),
                    None => self.shared_target(network, key).ok_or(Blocked::NoRoom),
                }
            }
            Direction::Export => {
                if externals.space(external, key, 1) == 0 {
                    return Err(Blocked::NoRoom);
                }
                // Absent chez soi : chez un ami qui le partage (spec 11.3).
                self.export_source(network, key).or_else(|| self.shared_source(network, key)).ok_or(Blocked::NothingToMove)
            }
        }
    }

    /// Le support que lit ou écrit ce transfert peut-il encore servir ?
    fn peer_valid(&self, transfer: &Transfer) -> bool {
        let Some(slot) = transfer.peer else { return false };
        // Son réseau, ou un ami qui partage l'objet (en écriture pour y ranger).
        let same_network = match (self.topology.network_index(slot.device), self.topology.network_index(transfer.device)) {
            (Some(peer), Some(own)) => peer == own || self.may_reach(own, peer, transfer.key, transfer.direction == Direction::Import),
            _ => false,
        };
        let entry_powered = self.devices.get(&transfer.device).is_some_and(|entry| entry.powered);
        let Some(device) = self.devices.get(&slot.device) else { return false };
        let Some(medium) = device.slots.get(slot.index).and_then(Option::as_ref) else { return false };
        let usable = match transfer.direction {
            Direction::Import => medium.room_for(&self.balance, transfer.key, 1) > 0,
            Direction::Export => medium.amount(transfer.key) > 0,
        };
        same_network && entry_powered && device.powered && usable
    }

    fn levels(&mut self, network: usize) -> &[(i32, Vec<Slot>)] {
        if self.media_levels[network].is_none() {
            let mut all: Vec<(i32, Slot)> = Vec::new();
            for &member in &self.topology.networks()[network].devices {
                let Some(device) = self.devices.get(&member) else { continue };
                for (index, medium) in device.slots.iter().enumerate() {
                    if medium.is_some() {
                        all.push((device.priority, Slot { device: member, index }));
                    }
                }
            }
            all.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            let mut levels: Vec<(i32, Vec<Slot>)> = Vec::new();
            for (priority, slot) in all {
                match levels.last_mut() {
                    Some((level, slots)) if *level == priority => slots.push(slot),
                    _ => levels.push((priority, vec![slot])),
                }
            }
            self.media_levels[network] = Some(levels);
        }
        self.media_levels[network].as_deref().expect("calculé à l'instant")
    }

    /// Où entre un objet (spec 5.2) : priorité la plus haute, puis un support qui contient déjà
    /// l'objet, puis le moins rempli ; à égalité, le premier appareil puis le premier emplacement.
    fn import_target(&mut self, network: usize, key: ResourceKey) -> Option<Slot> {
        self.levels(network);
        let levels = self.media_levels[network].as_deref().expect("calculé à l'instant");
        let candidate = |slot: Slot, priority: i32| self.import_candidate(network, key, slot, priority);
        // a moins rempli que b : used_a / cap_a < used_b / cap_b, sans flottant.
        let emptier = |a: &Medium, b: &Medium| {
            a.used() * b.capacity(&self.balance) < b.used() * a.capacity(&self.balance)
        };
        for (priority, slots) in levels {
            let mut best: Option<(Slot, &Medium)> = None;
            for slot in self.holders.of(key) {
                let Some(medium) = candidate(slot, *priority) else { continue };
                let better = best.is_none_or(|(other, current)| {
                    emptier(medium, current) || (!emptier(current, medium) && slot < other)
                });
                if better {
                    best = Some((slot, medium));
                }
            }
            if best.is_none() {
                for &slot in slots {
                    let Some(medium) = candidate(slot, *priority) else { continue };
                    if best.is_none_or(|(_, current)| emptier(medium, current)) {
                        best = Some((slot, medium));
                    }
                }
            }
            if let Some((slot, _)) = best {
                return Some(slot);
            }
        }
        None
    }

    /// Le support de cet emplacement, s'il peut recevoir `key` au niveau de priorité `priority`.
    fn import_candidate(&self, network: usize, key: ResourceKey, slot: Slot, priority: i32) -> Option<&Medium> {
        let device = self.devices.get(&slot.device)?;
        let medium = device.slots.get(slot.index)?.as_ref()?;
        let usable = device.priority == priority
            && device.powered
            && self.topology.network_index(slot.device) == Some(network)
            && medium.room_for(&self.balance, key, 1) > 0;
        usable.then_some(medium)
    }

    /// D'où sort un objet (spec 5.2) : priorité la plus basse ; à égalité, le premier appareil
    /// puis le premier emplacement.
    fn export_source(&self, network: usize, key: ResourceKey) -> Option<Slot> {
        self.holders
            .of(key)
            .filter_map(|slot| {
                let device = self.devices.get(&slot.device)?;
                let holds = device.slots.get(slot.index)?.as_ref()?.amount(key) > 0;
                (holds && device.powered && self.topology.network_index(slot.device) == Some(network))
                    .then_some((device.priority, slot))
            })
            .min()
            .map(|(_, slot)| slot)
    }

    /// Applique un partage calculé, et en lance un nouveau si les machines au travail ont changé.
    fn refresh_flow(&mut self) {
        if self.flow_job.as_ref().is_some_and(Job::is_ready) {
            let job = self.flow_job.take().expect("vérifié à l'instant");
            self.install_flow(job.wait(), true);
        }
        if !self.flow_dirty || self.flow_job.is_some() {
            return;
        }
        self.flow_dirty = false;
        self.times.flow_runs += 1;
        let mut work: Vec<(TransferId, DeviceId, DeviceId, u64)> = self
            .transfers
            .iter()
            .filter(|(_, t)| t.working())
            .map(|(&id, t)| (id, t.device, t.peer.expect("au travail").device, t.demand()))
            .collect();
        work.extend(self.lot_work());
        let topology = Arc::clone(&self.topology);
        if self.compute.threads_flow(work.len()) {
            self.flow_job = Some(Job::spawn(move || share(&topology, &work)));
        } else {
            self.install_flow(share(&topology, &work), false);
        }
    }

    /// `spread` : le résultat vient d'un worker et peut donner leur première part à des milliers
    /// de transferts d'un coup. Leurs crédits partent alors d'une phase propre à chacun (tirée de
    /// leur identifiant) : sinon ils déplaceraient leurs objets tous au même tick, à chaque
    /// période, et ce tick dépasserait son budget. Le débit moyen ne change pas.
    fn install_flow(&mut self, (granted, time): FlowResult, spread: bool) {
        self.times.flow = time;
        // Les lots des fabricateurs d'abord : il y en a peu, souvent aucun.
        let granted = if self.craft.lots.is_empty() {
            granted
        } else {
            let (lots, granted): (Vec<(TransferId, u64)>, Vec<(TransferId, u64)>) =
                granted.into_iter().partition(|(id, _)| self.craft.lots.contains_key(id));
            for (id, granted) in lots {
                let lot = self.craft.lots.get_mut(&id).expect("vérifié");
                if lot.working {
                    lot.bandwidth = Some(Bandwidth { demand: lot.demand(), granted, speed: lot_speed(lot) });
                }
            }
            granted
        };
        // Les résultats sont dans l'ordre des transferts : un seul parcours, sans recherche.
        let mut results = granted.into_iter().peekable();
        for (&id, transfer) in self.transfers.iter_mut() {
            while results.next_if(|&(other, _)| other < id).is_some() {}
            let Some((_, granted)) = results.next_if(|&(other, _)| other == id) else { continue };
            if transfer.working() {
                let demand = transfer.demand();
                if spread && transfer.bandwidth.is_none() {
                    let cost = TICKS_PER_SECOND * demand;
                    transfer.credit = (id.0.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 16) % cost;
                }
                transfer.bandwidth = Some(Bandwidth { demand, granted, speed: transfer.machine.speed });
            }
        }
    }

    /// Les déplacements, dans l'ordre des transferts.
    ///
    /// En entiers, sans arrondi (spec 1.4) : chaque tick, la machine gagne `granted × speed`
    /// crédits, et un objet en coûte `20 × demand`. À pleine bande passante, elle déplace donc
    /// `speed` objets par seconde ; avec la moitié, la moitié. Un transfert ne vérifie son support
    /// qu'au moment de déplacer quelque chose.
    fn move_items(&mut self, externals: &mut dyn Externals) -> TickReport {
        let mut report = TickReport::default();
        let mut ready = Vec::new();
        let (heat, slowed) = (&self.heat, self.heat_slowed);
        for (&id, transfer) in self.transfers.iter_mut() {
            let Some(bandwidth) = transfer.bandwidth.filter(|_| transfer.working()) else { continue };
            let mut gain = bandwidth.granted * bandwidth.speed;
            // Un support d'une baie chaude va moins vite.
            if slowed && let Some(state) = transfer.peer.and_then(|peer| heat.get(&peer.device)) {
                gain = gain * state.speed / 100;
            }
            let cost = TICKS_PER_SECOND * bandwidth.demand;
            transfer.credit = (transfer.credit + gain).min(gain + cost);
            let allowed = u128::from(transfer.credit / cost);
            if allowed > 0 {
                ready.push((id, allowed, cost));
            }
        }
        for (id, allowed, cost) in ready {
            if !self.peer_valid(&self.transfers[&id]) && !self.replan(id, externals) {
                continue;
            }
            let moved = self.apply(id, allowed, cost, externals);
            if moved > 0 {
                report.moved.push((id, moved));
            } else {
                // Plus rien à prendre ou plus de place de ce côté : un autre support, ou bloqué.
                self.replan(id, externals);
            }
            if self.transfers[&id].remaining == 0 {
                let transfer = self.transfers.remove(&id).expect("transfert listé");
                if let Some(peer) = transfer.peer.filter(|_| transfer.working()) {
                    self.track(transfer.device, false);
                    self.track(peer.device, false);
                }
                self.flow_dirty = true;
                report.finished.push(id);
            }
        }
        report
    }

    /// Le déplacement d'un transfert pour ce tick. Retrait et dépôt portent sur la même quantité.
    fn apply(&mut self, id: TransferId, allowed: u128, cost: u64, externals: &mut dyn Externals) -> u128 {
        // Chez un ami (spec 11.3) : son plafond borne ce qu'on y range. Sans lien entre réseaux,
        // rien à regarder (le chemin chaud des transferts reste le même).
        let crossing = if self.links.is_empty() {
            None
        } else {
            let transfer = &self.transfers[&id];
            let slot = transfer.peer.expect("support vérifié");
            match (self.topology.network_index(transfer.device), self.topology.network_index(slot.device)) {
                (Some(own), Some(peer)) if own != peer => Some((own, peer)),
                _ => None,
            }
        };
        let key = self.transfers[&id].key;
        let room = crossing.and_then(|(own, peer)| self.share_room(own, peer, key));
        let allowed = room.map_or(allowed, |room| allowed.min(room));
        let balance = &self.balance;
        let transfer = self.transfers.get_mut(&id).expect("transfert listé");
        let slot = transfer.peer.expect("support vérifié");
        let device = self.devices.get_mut(&slot.device).expect("support vérifié");
        if slot.index < 64 {
            device.active_media |= 1 << slot.index;
        }
        let medium = device.slots[slot.index].as_mut().expect("support vérifié");
        let key = transfer.key;
        let held = medium.amount(key) > 0;
        let wanted = allowed.min(transfer.remaining);
        let moved = match transfer.direction {
            Direction::Import => {
                let amount = medium.room_for(balance, key, wanted);
                let amount = externals.available(transfer.external, key, amount);
                if amount == 0 {
                    0
                } else {
                    let taken = externals.take(transfer.external, key, amount).min(amount);
                    let stored = medium.insert(balance, key, taken);
                    debug_assert_eq!(stored, taken, "la place a été vérifiée juste avant");
                    stored
                }
            }
            Direction::Export => {
                let amount = medium.amount(key).min(wanted);
                let amount = externals.space(transfer.external, key, amount);
                if amount == 0 {
                    0
                } else {
                    let extracted = medium.extract(key, amount);
                    let accepted = externals.put(transfer.external, key, extracted).min(extracted);
                    // Ce que l'inventaire a refusé au dernier moment retourne là d'où il vient.
                    let back = medium.insert(balance, key, extracted - accepted);
                    debug_assert_eq!(back, extracted - accepted, "la place vient d'être libérée");
                    accepted
                }
            }
        };
        match (held, medium.amount(key) > 0) {
            (false, true) => self.holders.add(key, slot),
            (true, false) => self.holders.remove(key, slot),
            _ => {}
        }
        if moved > 0 {
            self.journal.push(key);
        }
        transfer.credit -= u64::try_from(moved).expect("borné par le crédit") * cost;
        transfer.remaining -= moved;
        transfer.moved += moved;
        let stored = transfer.direction == Direction::Import;
        if let Some((own, peer)) = crossing {
            self.note_transfer(own, peer, key, moved, stored);
        }
        moved
    }
}

/// La vitesse d'un fabricateur, en crafts par seconde.
fn lot_speed(lot: &orders::Lot) -> u64 {
    lot.speed()
}

/// Les emplacements de serveur d'une baie, d'après son genre (les valeurs par défaut de
/// l'équilibrage, qui ne se règlent pas).
fn servers_len(kind: DeviceKind) -> usize {
    Balance::default().rack_servers(kind)
}

fn coolers_len(kind: DeviceKind) -> usize {
    if kind == DeviceKind::Exchanger { EXCHANGER_MODULES } else { 0 }
}

fn is_rack(kind: DeviceKind) -> bool {
    matches!(kind, DeviceKind::Rack | DeviceKind::LargeRack)
}

/// Le partage de la bande passante pour ces machines au travail : leurs routes dans l'arbre du
/// réseau, puis max-min (spec 1.4). Tourne sur un worker.
fn share(topology: &Topology, work: &[(TransferId, DeviceId, DeviceId, u64)]) -> FlowResult {
    let clock = Instant::now();
    let requests: Vec<FlowRequest> = work
        .iter()
        .map(|&(_, from, to, demand)| FlowRequest { links: topology.route(from, to).unwrap_or_default(), demand })
        .collect();
    let granted = flow::allocate(topology.node_count(), &requests, |node| topology.capacity(node));
    let result = work.iter().zip(granted).map(|(&(id, ..), granted)| (id, granted)).collect();
    (result, clock.elapsed())
}
