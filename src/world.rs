//! L'état de Nexus par niveau, et le lien entre les événements du jeu et le moteur.
//!
//! Règle de verrouillage (conception, « Multithreading ») : aucun verrou n'est tenu pendant un
//! appel au jeu qui pourrait relancer un hook de Nexus. Pendant son tick, un niveau est sorti de
//! la table ; les changements de blocs arrivent dans une file à part.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use mod_api::{
    BlockClick, Capability, Direction, Hand, Host, HostTransaction, Identifier, InteractionResult, ItemPlace,
    ItemResource, ItemStack, MenuReplace, ResourceHandler, ServerHost, Tag, Text, ENTITY_ITEMS, ITEMS,
};
use nexus_engine::{
    CableKind, Compute, DeviceId, DeviceKind, Engine, ExternalId, Externals, FilterRule, MatchMode, NetworkId,
    PortFilter, Pos, RemoteStock, ResourceKey, SERVER_SLOT_MEDIA, ServerKind, Side, Tier,
};

use crate::config::BalanceConfig;
use crate::exchanger;
use crate::fabricator;
use crate::phone::{self, PhoneData};
use crate::programs;
use crate::scheduler;
use crate::indicators::Indicators;
use crate::log;
use crate::net::{self, PortCell, PortUpdate};
use crate::port::{self, PortAction};
use crate::sessions::Sessions;
use crate::terminal::Action;
use crate::items::{self, ItemTable};
use crate::persist::{Drop, DropRecord, LEVEL, MediumRecord, SavedLevel};
use crate::rack::{self, RackAction};

/// Ce que Nexus reconnaît dans un bloc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Element {
    /// Un câble cuivre, une fibre ou un bloc de faisceau.
    Cable(CableKind),
    Switch(Tier),
    Drive,
    Pc,
    Rack,
    LargeRack,
    CreativeUps,
    /// Un port d'entrée ou de sortie, et le côté vers lequel il regarde.
    Port(DeviceKind, Side),
    Fabricator(Tier),
    Scheduler,
    Ups(Tier),
    Exchanger,
    AccessPoint(Tier),
    Satellite,
    Charger,
}

impl Element {
    /// Un port, tourné vers le bas tant que l'état du bloc n'a pas été lu.
    fn port_of(id: &str) -> Option<Element> {
        let (kind, tier): (fn(Tier) -> DeviceKind, &str) = match id.strip_prefix("nexus:import_port_") {
            Some(tier) => (DeviceKind::ImportPort, tier),
            None => (DeviceKind::ExportPort, id.strip_prefix("nexus:export_port_")?),
        };
        let tier = Tier::from_number(tier.parse().ok()?)?;
        Some(Element::Port(kind(tier), Side::Down))
    }

    /// Le même élément, orienté d'après l'état de son bloc : `facing` pour un port, `from` (le
    /// côté du bloc précédent) pour un faisceau.
    pub fn oriented<'a>(self, property: impl Fn(&str) -> Option<&'a str>) -> Element {
        match self {
            Element::Port(kind, side) => Element::Port(kind, property("facing").and_then(side_of).unwrap_or(side)),
            Element::Cable(CableKind::Bundle(side)) => {
                Element::Cable(CableKind::Bundle(property("from").and_then(side_of).unwrap_or(side)))
            }
            element => element,
        }
    }

    pub fn of_block(id: &str) -> Option<Element> {
        match id {
            "nexus:copper_cable_1" => Some(Element::Cable(CableKind::Copper(Tier::One))),
            "nexus:copper_cable_2" => Some(Element::Cable(CableKind::Copper(Tier::Two))),
            "nexus:copper_cable_3" => Some(Element::Cable(CableKind::Copper(Tier::Three))),
            "nexus:fiber_1" => Some(Element::Cable(CableKind::Fiber(Tier::One))),
            "nexus:fiber_2" => Some(Element::Cable(CableKind::Fiber(Tier::Two))),
            "nexus:bundle" => Some(Element::Cable(CableKind::Bundle(Side::Down))),
            "nexus:switch_1" => Some(Element::Switch(Tier::One)),
            "nexus:switch_2" => Some(Element::Switch(Tier::Two)),
            "nexus:switch_3" => Some(Element::Switch(Tier::Three)),
            "nexus:desktop_drive" => Some(Element::Drive),
            "nexus:desktop_pc" => Some(Element::Pc),
            "nexus:rack" => Some(Element::Rack),
            "nexus:large_rack" => Some(Element::LargeRack),
            "nexus:creative_ups" => Some(Element::CreativeUps),
            "nexus:fabricator_1" => Some(Element::Fabricator(Tier::One)),
            "nexus:fabricator_2" => Some(Element::Fabricator(Tier::Two)),
            "nexus:fabricator_3" => Some(Element::Fabricator(Tier::Three)),
            // Posé contre une machine, il la regarde comme un port son inventaire.
            "nexus:automate" => Some(Element::Port(DeviceKind::Automate, Side::Down)),
            "nexus:scheduler" => Some(Element::Scheduler),
            "nexus:ups_1" => Some(Element::Ups(Tier::One)),
            "nexus:ups_2" => Some(Element::Ups(Tier::Two)),
            "nexus:exchanger" => Some(Element::Exchanger),
            "nexus:access_point_1" => Some(Element::AccessPoint(Tier::One)),
            "nexus:access_point_2" => Some(Element::AccessPoint(Tier::Two)),
            "nexus:access_point_3" => Some(Element::AccessPoint(Tier::Three)),
            "nexus:satellite_antenna" => Some(Element::Satellite),
            "nexus:phone_charger" => Some(Element::Charger),
            _ => Element::port_of(id),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Change {
    Placed(Element),
    Removed(Element),
}

/// Le côté d'un bloc, d'après la valeur de sa propriété `facing`.
pub fn side_of(name: &str) -> Option<Side> {
    Side::ALL.into_iter().find(|side| side_name(*side) == name)
}

pub fn side_name(side: Side) -> &'static str {
    match side {
        Side::Down => "down",
        Side::Up => "up",
        Side::North => "north",
        Side::South => "south",
        Side::West => "west",
        Side::East => "east",
    }
}

fn direction(side: Side) -> Direction {
    Direction::ALL[side.index()]
}

/// L'inventaire que regarde un port : le bloc devant lui, par sa face tournée vers le port. Pour
/// reprendre les résultats de la machine d'un automate : sans face (`None`), toutes ses cases.
#[derive(Clone, Copy, Debug)]
struct PortTarget {
    pos: [i32; 3],
    side: Option<Direction>,
}

/// Les inventaires visés par les ports et les automates ont leurs identifiants à part de ceux des
/// joueurs.
const PORT_TARGETS: u32 = 1 << 31;
/// Ceux d'où les automates reprennent les résultats de leur machine.
const PULL_TARGETS: u32 = 1 << 30;
/// Ceux par où un automate pousse un ingrédient qui a sa face (spec 7.5) : la face sur 3 bits.
const FACE_TARGETS: u32 = 1 << 29;
/// L'identifiant d'appareil tient sur 26 bits dans ces identifiants.
const DEVICE_BITS: u32 = (1 << 26) - 1;

fn port_target_id(port: DeviceId) -> ExternalId {
    ExternalId(PORT_TARGETS | (port.0 as u32 & DEVICE_BITS))
}

fn pull_target_id(automate: DeviceId) -> ExternalId {
    ExternalId(PORT_TARGETS | PULL_TARGETS | (automate.0 as u32 & DEVICE_BITS))
}

fn face_target_id(automate: DeviceId, side: Side) -> ExternalId {
    ExternalId(PORT_TARGETS | FACE_TARGETS | ((side.index() as u32) << 26) | (automate.0 as u32 & DEVICE_BITS))
}

/// Un niveau chargé.
pub struct Level {
    pub engine: Engine,
    pub items: ItemTable,
    /// Les joueurs qui ont lancé un transfert, vus comme des inventaires extérieurs.
    pub players: HashMap<ExternalId, u128>,
    /// Supports sortis d'un lecteur cassé, en attente de tomber au sol.
    drops: Vec<(Pos, Drop)>,
    /// À réécrire dans la sauvegarde à la fin du tick.
    dirty: bool,
    /// La sauvegarde n'a pas pu être lue : on n'écrit rien par-dessus.
    read_only: bool,
    /// Le voyant rouge des câbles hors de portée.
    indicators: Indicators,
    /// Les terminaux ouverts sur les PC de ce niveau.
    sessions: Sessions,
    /// Les inventaires visés par les ports, refaits quand un port est posé ou cassé.
    port_targets: HashMap<ExternalId, PortTarget>,
    ports_dirty: bool,
    /// La version de l'équilibrage que suit le moteur.
    balance_version: u64,
    /// Les clés que le moteur a lues dans chaque fabricateur, pour ne relire que les changements.
    fabricator_keys: HashMap<Pos, Vec<Option<ItemStack>>>,
    /// Le dernier signal écrit dans l'état de chaque planificateur.
    scheduler_outputs: HashMap<Pos, bool>,
    /// Les liaisons satellite de ce niveau vers d'autres dimensions.
    pub satellites: Vec<SatelliteEnd>,
    /// Pour chaque port de sortie qui a des cases « mod » ou « tag » : son filtre, les types
    /// connus déjà vérifiés, et ceux qui y répondent (spec 9.1).
    export_candidates: HashMap<DeviceId, (PortFilter, usize, Vec<ResourceKey>)>,
    /// Le propriétaire de chaque réseau, pour le partage : le premier joueur qui l'a réglé.
    pub owners: HashMap<NetworkId, u128>,
}

/// Un bout de liaison satellite : un réseau d'ici, relié à un réseau d'une autre dimension. La
/// liaison vaut quand l'autre niveau a le bout inverse, et que les deux réseaux ont une antenne
/// alimentée et un serveur réseau.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SatelliteEnd {
    pub network: NetworkId,
    pub dimension: String,
    pub remote: NetworkId,
}

impl Level {
    fn load(host: &mut dyn ServerHost, config: &BalanceConfig) -> Level {
        let mut items = ItemTable::default();
        let saved = LEVEL.get(host, mod_api::Holder::Level);
        let (balance_version, balance) = config.current();
        let empty = || Engine::new(balance.clone());
        let mut satellites = Vec::new();
        let mut owners = HashMap::new();
        let (mut engine, drops, read_only) = match saved {
            Ok(saved) => {
                owners = saved.owners.iter().map(|&(network, player)| (NetworkId(network), player)).collect();
                satellites = saved
                    .satellites
                    .iter()
                    .map(|(here, dimension, there)| SatelliteEnd {
                        network: NetworkId(*here),
                        dimension: dimension.clone(),
                        remote: NetworkId(*there),
                    })
                    .collect();
                let (state, drops) = saved.restore(host_ref(host), &mut items);
                match Engine::from_state(balance.clone(), state) {
                    Ok(engine) => (engine, drops, false),
                    Err(error) => {
                        log::error(format!("sauvegarde incohérente ({error:?}) : le niveau reste en lecture seule"));
                        (empty(), drops, true)
                    }
                }
            }
            Err(error) => {
                log::error(format!("sauvegarde illisible ({error:?}) : le niveau reste en lecture seule"));
                (empty(), Vec::new(), true)
            }
        };
        // Topologie et partage sur des workers dès que le réseau est gros (conception).
        engine.set_compute(Compute::threads());
        Level {
            engine,
            items,
            players: HashMap::new(),
            drops,
            dirty: false,
            read_only,
            indicators: Indicators::default(),
            sessions: Sessions::default(),
            port_targets: HashMap::new(),
            ports_dirty: true,
            balance_version,
            fabricator_keys: HashMap::new(),
            scheduler_outputs: HashMap::new(),
            satellites,
            owners,
            export_candidates: HashMap::new(),
        }
    }

    /// Une fois par seconde : les objets connus qui répondent aux cases « mod » ou « tag » des
    /// ports de sortie. Seuls les types nouveaux (ou tous, si le filtre a changé) se vérifient,
    /// au plus `EXPORT_SCAN` par port et par seconde : jamais tout le stock à chaque recherche.
    fn sync_export_candidates(&mut self, host: &dyn Host) {
        const EXPORT_SCAN: usize = 4_096;
        let ports: Vec<(DeviceId, PortFilter)> = self
            .engine
            .devices()
            .filter(|(_, device)| matches!(device.kind(), DeviceKind::ExportPort(_)))
            .filter_map(|(id, device)| {
                let filter = device.port()?.filter().clone();
                filter.cells().iter().flatten().any(|rule| rule.mode != MatchMode::Exact).then_some((id, filter))
            })
            .collect();
        let gone: Vec<DeviceId> =
            self.export_candidates.keys().copied().filter(|id| !ports.iter().any(|(port, _)| port == id)).collect();
        for id in gone {
            self.export_candidates.remove(&id);
            self.engine.set_port_candidates(id, Vec::new());
        }
        let known = self.items.len();
        for (id, filter) in ports {
            let entry = self.export_candidates.entry(id).or_insert_with(|| (filter.clone(), 0, Vec::new()));
            if entry.0 != filter {
                *entry = (filter.clone(), 0, Vec::new());
            }
            if entry.1 >= known {
                continue;
            }
            let rules: Vec<&FilterRule> = filter.cells().iter().flatten().filter(|rule| rule.mode != MatchMode::Exact).collect();
            let end = known.min(entry.1 + EXPORT_SCAN);
            for index in entry.1..end {
                let key = ResourceKey(index as u32);
                if rules.iter().any(|rule| rule_matches(host, &self.items, rule, key)) {
                    entry.2.push(key);
                }
            }
            entry.1 = end;
            self.engine.set_port_candidates(id, entry.2.clone());
        }
    }

    fn save(&mut self, host: &mut dyn ServerHost) {
        if self.read_only {
            return;
        }
        let mut saved = SavedLevel::of(&self.engine.state(), &self.drops, &self.items);
        saved.satellites = self.satellites.iter().map(|end| (end.network.0, end.dimension.clone(), end.remote.0)).collect();
        saved.owners = self.owners.iter().map(|(network, &player)| (network.0, player)).collect();
        if let Err(error) = LEVEL.set(host, mod_api::Holder::Level, saved) {
            log::error(format!("écriture de la sauvegarde refusée : {error:?}"));
        }
        self.dirty = false;
    }

    fn apply(&mut self, pos: Pos, change: Change) {
        match change {
            Change::Placed(Element::Cable(kind)) => {
                let _ = self.engine.place_cable(pos, kind);
            }
            Change::Placed(Element::Switch(tier)) => {
                let _ = self.engine.place_device(pos, DeviceKind::Switch(tier));
            }
            Change::Placed(Element::Drive) => {
                let _ = self.engine.place_device(pos, DeviceKind::DesktopDrive);
            }
            Change::Placed(Element::Pc) => {
                let _ = self.engine.place_device(pos, DeviceKind::Pc);
            }
            Change::Placed(Element::Rack) => {
                let _ = self.engine.place_device(pos, DeviceKind::Rack);
            }
            Change::Placed(Element::LargeRack) => {
                let _ = self.engine.place_device(pos, DeviceKind::LargeRack);
            }
            Change::Placed(Element::CreativeUps) => {
                let _ = self.engine.place_device(pos, DeviceKind::CreativeUps);
            }
            Change::Placed(Element::Port(kind, face)) => {
                let _ = self.engine.place_port(pos, kind, face);
                self.ports_dirty = true;
                self.fabricator_keys.remove(&pos);
            }
            Change::Placed(Element::Ups(tier)) => {
                let _ = self.engine.place_device(pos, DeviceKind::Ups(tier));
            }
            Change::Placed(Element::Exchanger) => {
                let _ = self.engine.place_device(pos, DeviceKind::Exchanger);
            }
            Change::Placed(Element::AccessPoint(tier)) => {
                let _ = self.engine.place_device(pos, DeviceKind::AccessPoint(tier));
            }
            Change::Placed(Element::Satellite) => {
                let _ = self.engine.place_device(pos, DeviceKind::Satellite);
            }
            Change::Placed(Element::Charger) => {
                let _ = self.engine.place_device(pos, DeviceKind::Charger);
            }
            Change::Placed(Element::Scheduler) => {
                let _ = self.engine.place_device(pos, DeviceKind::Scheduler);
                self.scheduler_outputs.remove(&pos);
            }
            Change::Placed(Element::Fabricator(tier)) => {
                let _ = self.engine.place_device(pos, DeviceKind::Fabricator(tier));
                // Ses clés sont relues à son prochain tick.
                self.fabricator_keys.remove(&pos);
            }
            Change::Removed(Element::Cable(_)) => {
                self.engine.remove_cable(pos);
            }
            Change::Removed(
                Element::Drive
                | Element::Pc
                | Element::Rack
                | Element::LargeRack
                | Element::CreativeUps
                | Element::Port(..)
                | Element::Switch(_)
                | Element::Fabricator(_)
                | Element::Scheduler
                | Element::Ups(_)
                | Element::Exchanger
                | Element::AccessPoint(_)
                | Element::Satellite
                | Element::Charger,
            ) => {
                self.fabricator_keys.remove(&pos);
                self.scheduler_outputs.remove(&pos);
                self.ports_dirty |= matches!(change, Change::Removed(Element::Port(..)));
                if let Some(removed) = self.engine.device_at(pos).and_then(|id| self.engine.remove_device(id)) {
                    self.drops.extend(removed.media.into_iter().map(|medium| (pos, Drop::Medium(medium))));
                    self.drops.extend(
                        removed.servers.into_iter().map(|server| (pos, Drop::Server(server.kind, server.media, server.parts))),
                    );
                    // Les clés d'un fabricateur sont dans le conteneur de son bloc, qui les fait
                    // tomber : le moteur n'en avait qu'une copie des programmes.
                    self.drops.extend(removed.loose.into_iter().map(|(key, amount)| (pos, Drop::Items(key, amount))));
                }
            }
        }
        self.dirty = true;
    }

    /// Fait tomber au sol les supports des lecteurs cassés. Ceux qui ne peuvent pas tomber
    /// maintenant restent en attente (et dans la sauvegarde) : rien n'est perdu.
    fn drop_media(&mut self, host: &mut dyn ServerHost) {
        if self.drops.is_empty() {
            return;
        }
        let Some(level) = host.level(host.dimension()) else { return };
        let pending = std::mem::take(&mut self.drops);
        // Des objets en vrac tombent par piles : au plus 64 piles par tick, le reste au suivant.
        let mut stacks_left = 64;
        for (pos, drop) in pending {
            let mut drop = drop;
            loop {
                let record = DropRecord::of(&drop, &self.items);
                let stack = if stacks_left > 0 { items::drop_stack(host_ref(host), &record) } else { None };
                let count = stack.as_ref().map_or(0, |stack| u128::from(stack.count()));
                let spawned = stack.and_then(|stack| {
                    let (x, y, z) = (f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5);
                    level.spawn_item(host, x, y, z, stack, 10).ok().flatten()
                });
                if spawned.is_none() {
                    self.drops.push((pos, drop));
                    break;
                }
                stacks_left -= 1;
                match drop {
                    Drop::Items(key, amount) if amount > count => drop = Drop::Items(key, amount - count),
                    _ => break,
                }
            }
        }
        self.dirty = true;
    }

    /// L'inventaire extérieur qui représente ce joueur.
    pub fn player_inventory(&mut self, uuid: u128) -> ExternalId {
        if let Some((&id, _)) = self.players.iter().find(|(_, player)| **player == uuid) {
            return id;
        }
        let id = ExternalId(self.players.len() as u32 + 1);
        self.players.insert(id, uuid);
        id
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Chaque port regarde le bloc devant lui : le moteur le connaît par un identifiant
    /// d'inventaire, que [`GameInventories`] relie à ce bloc.
    fn sync_ports(&mut self) {
        if !self.ports_dirty {
            return;
        }
        self.ports_dirty = false;
        self.port_targets.clear();
        let ports: Vec<(DeviceId, Pos, Side)> = self
            .engine
            .devices()
            .filter_map(|(id, device)| Some((id, device.pos(), device.port()?.face())))
            .collect();
        for (id, pos, face) in ports {
            let target = face.of(pos);
            let external = port_target_id(id);
            self.port_targets.insert(external, PortTarget { pos: [target.x, target.y, target.z], side: Some(direction(face.opposite())) });
            self.engine.set_port_target(id, Some(external));
        }
        // Un automate pousse par la face de sa machine qui le touche, et reprend par toutes.
        let automates: Vec<(DeviceId, Pos, Side)> = self
            .engine
            .devices()
            .filter_map(|(id, device)| Some((id, device.pos(), device.automate()?.face)))
            .collect();
        for (id, pos, face) in automates {
            let target = face.of(pos);
            let at = [target.x, target.y, target.z];
            let (push, pull) = (port_target_id(id), pull_target_id(id));
            self.port_targets.insert(push, PortTarget { pos: at, side: Some(direction(face.opposite())) });
            self.port_targets.insert(pull, PortTarget { pos: at, side: None });
            self.engine.set_automate_targets(id, Some(push), Some(pull));
            // Les six faces de la machine, pour les ingrédients qui ont la leur.
            let faces = Side::ALL.map(|side| {
                let external = face_target_id(id, side);
                self.port_targets.insert(external, PortTarget { pos: at, side: Some(direction(side)) });
                Some(external)
            });
            self.engine.set_automate_faces(id, faces);
        }
    }

    /// Les cases d'un port, pour son écran.
    fn port_update(&self, id: DeviceId) -> Option<PortUpdate> {
        let port = self.engine.device(id)?.port()?;
        let cells = port
            .filter()
            .cells()
            .iter()
            .map(|cell| {
                let rule = cell.as_ref()?;
                let identity = self.items.identity(rule.key)?.clone();
                let nbt = Tag::Compound(identity).to_network_bytes().ok()?;
                let (mode, tag) = match &rule.mode {
                    MatchMode::Exact => (PortCell::EXACT, String::new()),
                    MatchMode::Mod => (PortCell::MOD, String::new()),
                    MatchMode::Tag(tag) => (PortCell::TAG, tag.clone()),
                };
                Some(PortCell { nbt, mode, tag })
            })
            .collect();
        Some(PortUpdate { whitelist: port.filter().whitelist, auto_order: port.auto_order(), cells })
    }
}

/// Remplace la pile d'un emplacement (même objet, même nombre) par `stack`, ses données
/// changées : le smartphone en main garde sa place.
fn set_stack(host: &mut dyn ServerHost, place: &ItemPlace, stack: ItemStack) -> bool {
    let done: Result<(), ()> = host.transaction(|host, tx| if place.edit(host, tx, |held| *held = stack) { Ok(()) } else { Err(()) });
    done.is_ok()
}

/// `&mut dyn ServerHost` vu comme `&dyn Host`.
pub fn host_ref(host: &mut dyn ServerHost) -> &dyn Host {
    host
}

#[derive(Default)]
pub struct World {
    levels: Mutex<HashMap<&'static str, Level>>,
    pending: Mutex<Vec<(&'static str, Pos, Change)>>,
    /// L'équilibrage du serveur : fichier de config et data packs.
    pub balance: Arc<BalanceConfig>,
    /// Les smartphones ouverts, par joueur.
    phones: Mutex<HashMap<u128, Phone>>,
    /// Les actions reçues des smartphones, traitées au tick du niveau du joueur.
    phone_actions: Mutex<Vec<(u128, PhoneInput)>>,
    /// Les invitations au partage entre amis, en attente.
    pub invites: crate::sharing::Invites,
    /// Les tickets de chunk des antennes satellite.
    tickets: std::sync::OnceLock<mod_api::TicketController>,
}

/// Ce que fait un joueur dans l'écran de son smartphone.
#[derive(Clone, Copy, Debug)]
enum PhoneInput {
    /// Un clic sur le terminal : l'identifiant de bouton qu'aurait envoyé le PC.
    Action(i32),
    /// Un clic sur une pile de son inventaire (numéro d'emplacement du menu) : elle entre dans
    /// le réseau.
    QuickMove(usize),
}

/// Un smartphone ouvert : son réseau, la main qui le tient, la borne par laquelle il travaille
/// et sa batterie.
#[derive(Clone)]
struct Phone {
    dimension: &'static str,
    /// Le réseau auquel le smartphone est lié.
    home: NetworkId,
    /// Le réseau dont les bornes le servent : le sien, ou dans une autre dimension un réseau
    /// relié au sien par satellite.
    network: NetworkId,
    hand: Hand,
    access_point: Pos,
    battery: u64,
}

impl World {
    /// Un bloc a changé (hook `on_block_state_change`, côté serveur). Seul le changement est noté.
    pub fn block_changed(&self, dimension: &'static str, pos: Pos, old: Option<Element>, new: Option<Element>) {
        if old == new {
            return;
        }
        let mut pending = self.pending.lock().expect("file des changements");
        if let Some(old) = old {
            pending.push((dimension, pos, Change::Removed(old)));
        }
        if let Some(new) = new {
            pending.push((dimension, pos, Change::Placed(new)));
        }
    }

    /// Le tick d'un niveau, une fois par tick serveur, sur le niveau en place.
    pub fn tick(&self, host: &mut dyn ServerHost) {
        let dimension = host.dimension();
        let taken = self.levels.lock().expect("niveaux").remove(dimension);
        log::flush(&*host);
        let mut level = taken.unwrap_or_else(|| Level::load(host, &self.balance));
        if let Some((version, balance)) = self.balance.newer_than(level.balance_version) {
            level.engine.set_balance(balance);
            level.balance_version = version;
        }
        let changes: Vec<(Pos, Change)> = {
            let mut pending = self.pending.lock().expect("file des changements");
            let (mine, others): (Vec<_>, Vec<_>) = pending.drain(..).partition(|(d, _, _)| *d == dimension);
            *pending = others;
            mine.into_iter().map(|(_, pos, change)| (pos, change)).collect()
        };
        for (pos, change) in changes {
            level.apply(pos, change);
        }
        level.sync_ports();
        if level.engine.ticks().is_multiple_of(20) {
            level.sync_export_candidates(host_ref(host));
        }
        level.drop_media(host);
        let report = {
            let mut inventories =
                GameInventories { host, players: &level.players, ports: &level.port_targets, items: &mut level.items };
            level.engine.tick(&mut inventories)
        };
        if !report.moved.is_empty() || !report.finished.is_empty() || report.orders_changed {
            level.dirty = true;
        }
        level.indicators.sync(host, &mut level.engine);
        level.sessions.sync(host, &mut level.engine, &level.items, &level.owners, &level.satellites);
        if level.dirty {
            level.save(host);
        }
        let second = level.engine.ticks().is_multiple_of(20);
        self.levels.lock().expect("niveaux").insert(dimension, level);
        if second {
            self.sync_satellites(dimension);
        }
        self.run_phones(host, dimension, second);
    }

    pub fn unload(&self, dimension: &str) {
        self.levels.lock().expect("niveaux").retain(|key, _| *key != dimension);
    }

    /// Travaille sur un niveau chargé, sans appel au jeu pendant que le verrou est tenu.
    pub fn with_level<R>(&self, dimension: &str, f: impl FnOnce(&mut Level) -> R) -> Option<R> {
        self.levels.lock().expect("niveaux").get_mut(dimension).map(f)
    }

    /// L'énergie que le tampon d'un lecteur a reçue ; renvoie ce que le réseau a accepté.
    pub fn feed_energy(&self, dimension: &str, pos: Pos, amount: u64) -> u64 {
        self.with_level(dimension, |level| {
            level.engine.device_at(pos).map_or(0, |id| level.engine.receive_energy(id, amount))
        })
        .unwrap_or(0)
    }

    /// Clic droit sur un lecteur avec un support en main (disquette ou CD) : il entre dans le
    /// premier emplacement libre. Un support que le lecteur n'accepte pas reste en main.
    pub fn insert_medium(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
        let stack = click.stack?;
        let (family, tier) = items::medium_kind(host_ref(host), stack)?;
        if stack.count() != 1 {
            return Some(InteractionResult::Fail);
        }
        let dimension = host.dimension();
        let pos = Pos::new(click.pos[0], click.pos[1], click.pos[2]);
        let free = self.with_level(dimension, |level| {
            let id = level.engine.device_at(pos)?;
            let device = level.engine.device(id)?;
            if !level.engine.balance().accepts(device.kind(), family) {
                return None;
            }
            let index = device.slots().iter().position(Option::is_none)?;
            Some((id, index))
        });
        let Some(Some((id, index))) = free else {
            return Some(InteractionResult::Fail);
        };
        let contents = items::medium_contents(stack);
        // D'abord retirer le support de la main, ensuite seulement le mettre dans le lecteur.
        let player = host.player(click.player)?;
        let slot = match click.hand {
            mod_api::Hand::Main => player.selected_slot(host_ref(host))? as u32,
            mod_api::Hand::Off => 40,
        };
        player.set_inventory_slot(host, slot, None).ok()?;
        let record = MediumRecord { family, tier, contents };
        let inserted = self.with_level(dimension, |level| {
            let medium = record.restore(host_ref(host), &mut level.items);
            let result = level.engine.insert_medium(id, index, medium);
            level.mark_dirty();
            result
        });
        if let Some(Err(medium)) = inserted {
            // Impossible en pratique (l'emplacement était libre au même tick) ; on rend le support.
            log::warn("emplacement pris entre-temps, support rendu");
            self.give_back(host, click.player, dimension, Drop::Medium(medium));
        }
        Some(InteractionResult::Success)
    }

    /// Clic droit sur un PC : son terminal s'ouvre pour ce joueur.
    pub fn open_terminal(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
        let opened = open_menu(host, click)?;
        if opened {
            let pos = Pos::new(click.pos[0], click.pos[1], click.pos[2]);
            self.with_level(host.dimension(), |level| {
                if let Some(plan) = level.sessions.open(click.player, pos) {
                    level.engine.forget_plan(plan);
                }
            });
            // La grille de programme repart vide.
            programs::send(host, click.player, &programs::Draft::default(), programs::Notice::None);
        }
        Some(if opened { InteractionResult::Success } else { InteractionResult::Fail })
    }

    /// Clic droit sur un port : son écran s'ouvre, et le joueur reçoit ses cases de filtre.
    pub fn open_port(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
        let opened = open_menu(host, click)?;
        if opened {
            self.send_port(host, click.player, Pos::new(click.pos[0], click.pos[1], click.pos[2]));
        }
        Some(if opened { InteractionResult::Success } else { InteractionResult::Fail })
    }

    /// Envoie au joueur les cases du port en `pos` : vides si le moteur ne le connaît pas encore
    /// (posé à l'instant), pour ne jamais montrer celles d'un autre port.
    fn send_port(&self, host: &mut dyn ServerHost, player: u128, pos: Pos) {
        let update = self
            .with_level(host.dimension(), |level| level.engine.device_at(pos).and_then(|id| level.port_update(id)))
            .flatten()
            .unwrap_or_default();
        let (Some(channel), Some(player)) = (net::port(), host.player(player)) else { return };
        if let Err(error) = channel.send(host, player, &update) {
            log::warn(format!("envoi des filtres d'un port refusé : {error:?}"));
        }
    }

    /// Un clic dans l'écran d'un port : un objet en main est copié dans la case (il reste en
    /// main) ; main vide, un clic gauche vide la case et un clic droit change sa façon de
    /// comparer ; le bouton passe d'une liste à l'autre. Le joueur reçoit les cases à jour.
    pub fn port_action(
        &self,
        host: &mut dyn ServerHost,
        player: u128,
        pos: [i32; 3],
        action: PortAction,
        carried: &Option<ItemStack>,
    ) {
        let dimension = host.dimension();
        let pos = Pos::new(pos[0], pos[1], pos[2]);
        let carried = carried.as_ref().and_then(|stack| self.item_key(host, dimension, &ItemResource::of(stack)));
        let changed = self
            .with_level(dimension, |level| {
                let id = level.engine.device_at(pos)?;
                let device = level.engine.device(id)?;
                let import = matches!(device.kind(), DeviceKind::ImportPort(_));
                let port = device.port()?;
                let face = port.face();
                let mut filter = port.filter().clone();
                match action {
                    PortAction::Toggle if import => filter.whitelist = !filter.whitelist,
                    // Un port de sortie : commander, ou non, ce qui manque.
                    PortAction::Toggle => {
                        let auto_order = !port.auto_order();
                        level.engine.set_port_auto_order(id, auto_order);
                        level.mark_dirty();
                        return level.port_update(id);
                    }
                    PortAction::Cell { index, right } => {
                        let current = filter.cells().get(index).cloned().flatten();
                        match (carried, current) {
                            (Some(key), _) => filter.set(index, Some(FilterRule { key, mode: MatchMode::Exact })),
                            (None, Some(rule)) if right => {
                                let mode = next_mode(host_ref(host), &level.items, &rule);
                                filter.set(index, Some(FilterRule { mode, ..rule }));
                            }
                            (None, Some(_)) if !right => filter.set(index, None),
                            _ => return None,
                        }
                    }
                }
                level.engine.set_port(id, face, filter);
                level.mark_dirty();
                level.port_update(id)
            })
            .flatten();
        if changed.is_some() {
            self.send_port(host, player, pos);
        }
    }

    /// L'état d'un port pour son écran (données du menu), s'il a changé.
    pub fn port_data(&self, dimension: &str, pos: [i32; 3], current: &[i32]) -> Option<Vec<i32>> {
        self.with_level(dimension, |level| {
            let id = level.engine.device_at(Pos::new(pos[0], pos[1], pos[2]))?;
            let device = level.engine.device(id)?;
            let port = device.port()?;
            let working = port.transfer().and_then(|t| level.engine.transfer(t)).is_some_and(|t| t.blocked.is_none());
            let status = match (device.powered(), working) {
                (false, _) => port::STATUS_UNPOWERED,
                (true, true) => port::STATUS_WORKING,
                (true, false) => port::STATUS_WAITING,
            };
            let data = vec![status, i32::try_from(port.idle_delay()).unwrap_or(i32::MAX)];
            (data != current).then_some(data)
        })
        .flatten()
    }

    /// Clic droit sur un fabricateur : l'écran de ses clés s'ouvre.
    pub fn open_fabricator(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
        let opened = open_menu(host, click)?;
        Some(if opened { InteractionResult::Success } else { InteractionResult::Fail })
    }

    /// Les clés d'un fabricateur ont changé : le moteur relit leurs programmes. Une clé vierge,
    /// ou d'un programme qui n'est pas une recette d'établi, ne compte pas.
    pub fn sync_fabricator(&self, host: &dyn Host, dimension: &str, pos: [i32; 3], keys: &[Option<ItemStack>]) {
        let pos = Pos::new(pos[0], pos[1], pos[2]);
        self.with_level(dimension, |level| {
            if level.fabricator_keys.get(&pos).is_some_and(|known| known == keys) {
                return;
            }
            let Some(id) = level.engine.device_at(pos) else { return };
            for (index, key) in keys.iter().enumerate().take(nexus_engine::FABRICATOR_PROGRAMS) {
                let program = key.as_ref().and_then(items::key_program).and_then(|record| record.restore(host, &mut level.items));
                let current = level.engine.device(id).and_then(|device| device.programs().get(index).cloned()).flatten();
                if current == program {
                    continue;
                }
                level.engine.take_program(id, index);
                if let Some(program) = program {
                    let _ = level.engine.insert_program(id, index, program);
                }
            }
            level.fabricator_keys.insert(pos, keys.to_vec());
            level.mark_dirty();
        });
    }

    /// Les modules d'un échangeur ont pu changer : le moteur recopie ceux de son conteneur. Puis
    /// les données de son écran : la baie qu'il refroidit et sa chaleur.
    pub fn sync_exchanger(&self, host: &dyn Host, dimension: &str, pos: [i32; 3], modules: &[Option<ItemStack>], current: &[i32]) -> Option<Vec<i32>> {
        self.with_level(dimension, |level| {
            let id = level.engine.device_at(Pos::new(pos[0], pos[1], pos[2]))?;
            for index in 0..nexus_engine::EXCHANGER_MODULES {
                let cooler = modules.get(index).and_then(Option::as_ref).and_then(|stack| items::cooler_kind(host, stack));
                if level.engine.device(id)?.coolers().get(index).copied().flatten() != cooler {
                    level.engine.set_cooler(id, index, cooler);
                }
            }
            let data = exchanger::data(&level.engine, id);
            (data != current).then_some(data)
        })
        .flatten()
    }

    /// Le bouton de l'écran d'un automate : attendre, ou non, que sa machine soit vide.
    pub fn toggle_automate_wait(&self, dimension: &str, pos: [i32; 3]) {
        self.with_level(dimension, |level| {
            let Some(id) = level.engine.device_at(Pos::new(pos[0], pos[1], pos[2])) else { return };
            let wait = level.engine.device(id).and_then(|device| device.automate()).is_some_and(|config| config.wait_empty);
            level.engine.set_automate_wait(id, !wait);
            level.mark_dirty();
        });
    }

    /// L'état d'un fabricateur ou d'un automate pour son écran : au travail, en attente ou sans
    /// énergie, puis les crafts qui restent à son lot, puis pour un automate son mode d'attente.
    pub fn fabricator_data(&self, dimension: &str, pos: [i32; 3], current: &[i32]) -> Option<Vec<i32>> {
        self.with_level(dimension, |level| {
            let id = level.engine.device_at(Pos::new(pos[0], pos[1], pos[2]))?;
            let powered = level.engine.device(id)?.powered();
            let lot = level.engine.fabricator_lot(id);
            let status = match (powered, lot) {
                (false, _) => fabricator::STATUS_UNPOWERED,
                (true, Some((_, true))) => fabricator::STATUS_WORKING,
                _ => fabricator::STATUS_WAITING,
            };
            let left = lot.map_or(0, |(left, _)| i32::try_from(left).unwrap_or(i32::MAX));
            let automate = level.engine.device(id).and_then(|device| device.automate().cloned());
            // Un automate travaille tant que son lot est dans la machine.
            let status = if automate.is_some() && powered && lot.is_some() { fabricator::STATUS_WORKING } else { status };
            let mut data = vec![status, left];
            if let Some(config) = automate {
                data.push(i32::from(config.wait_empty));
            }
            (data != current).then_some(data)
        })
        .flatten()
    }

    /// Un clic dans l'onglet programmes : la grille change (l'objet porté y est copié, sans être
    /// pris), ou sa recette s'écrit sur une clé vierge. Le joueur reçoit la grille à jour.
    fn program_action(&self, host: &mut dyn ServerHost, player: u128, action: Action, carried: Option<&ItemStack>) {
        let dimension = host.dimension();
        let draft = self
            .with_level(dimension, |level| {
                let draft = level.sessions.draft(player)?;
                match action {
                    // Maj + clic sur un ingrédient (32 en plus) : sa face suivante.
                    Action::DraftCell(index) if index & 32 != 0 => programs::next_face(draft, (index & 15) as usize),
                    // Un clic droit arrive avec 16 en plus.
                    Action::DraftCell(index) => programs::click(draft, (index & 15) as usize, index & 16 != 0, carried),
                    Action::ClearDraft => {
                        draft.grid = vec![None; 9];
                        draft.outputs = vec![None; 3];
                        draft.faces = vec![0; 9];
                    }
                    Action::ToggleMode => draft.processing = !draft.processing,
                    Action::NextChance => draft.chance = programs::next_chance(draft.chance),
                    Action::NextMaxTries => draft.max_tries = programs::next_max_tries(draft.max_tries),
                    _ => {}
                }
                Some(draft.clone())
            })
            .flatten();
        let Some(draft) = draft else { return };
        let notice = if action == Action::Write { programs::write(host, player, &draft) } else { programs::Notice::None };
        programs::send(host, player, &draft, notice);
    }

    /// Clic droit sur un planificateur : son écran s'ouvre, et le joueur reçoit ses règles.
    pub fn open_scheduler(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
        let opened = open_menu(host, click)?;
        if opened {
            self.send_rules(host, click.player, Pos::new(click.pos[0], click.pos[1], click.pos[2]));
        }
        Some(if opened { InteractionResult::Success } else { InteractionResult::Fail })
    }

    fn send_rules(&self, host: &mut dyn ServerHost, player: u128, pos: Pos) {
        let update = self
            .with_level(host.dimension(), |level| {
                let id = level.engine.device_at(pos)?;
                let rules = level.engine.scheduler(id)?.rules().to_vec();
                let lines = rules
                    .iter()
                    .map(|rule| {
                        let (trigger, value, action, amount) = scheduler::codes(rule);
                        let item = rule
                            .key
                            .and_then(|key| level.items.identity(key))
                            .and_then(|nbt| Tag::Compound(nbt.clone()).to_network_bytes().ok());
                        net::RuleLine { trigger, value, item, action, amount }
                    })
                    .collect();
                Some(net::SchedulerUpdate { rules: lines })
            })
            .flatten();
        let (Some(update), Some(channel), Some(target)) = (update, net::scheduler(), host.player(player)) else { return };
        if let Err(error) = channel.send(host, target, &update) {
            log::warn(format!("envoi des règles refusé : {error:?}"));
        }
    }

    /// Un clic dans l'écran d'un planificateur : la règle change, le joueur la reçoit.
    pub fn scheduler_action(&self, host: &mut dyn ServerHost, player: u128, pos: [i32; 3], id: i32, carried: Option<&ItemStack>) {
        let Some((op, index)) = scheduler::Op::from_id(id) else { return };
        let dimension = host.dimension();
        let key = carried.and_then(|stack| self.item_key(host, dimension, &ItemResource::of(stack)));
        let pos = Pos::new(pos[0], pos[1], pos[2]);
        self.with_level(dimension, |level| {
            let Some(device) = level.engine.device_at(pos) else { return };
            let Some(mut rule) = level.engine.scheduler(device).and_then(|s| s.rules().get(index).copied()) else { return };
            scheduler::apply(&mut rule, op, key);
            level.engine.set_rule(device, index, rule);
            level.mark_dirty();
        });
        self.send_rules(host, player, pos);
    }

    /// Chaque tick d'un planificateur : le signal reçu va au moteur, le signal émis va dans
    /// l'état du bloc (propriété `powered`, lue par `block_signal`) ; puis les voyants de
    /// l'écran, s'ils ont changé.
    pub fn scheduler_tick(&self, host: &mut dyn ServerHost, pos: [i32; 3], current: &[i32]) -> Option<Vec<i32>> {
        let dimension = host.dimension();
        let input = host.level(dimension).is_some_and(|level| level.has_neighbor_signal(host_ref(host), pos));
        let at = Pos::new(pos[0], pos[1], pos[2]);
        let (output, changed, data) = self
            .with_level(dimension, |level| {
                let id = level.engine.device_at(at)?;
                level.engine.set_scheduler_input(id, input);
                let scheduler = level.engine.scheduler(id)?;
                let output = scheduler.output();
                let data = scheduler::data((0..nexus_engine::SCHEDULER_RULES).map(|index| scheduler.active(index)), output);
                let changed = level.scheduler_outputs.insert(at, output) != Some(output);
                Some((output, changed, data))
            })
            .flatten()?;
        if changed {
            host.set_block_property(pos, "powered", if output { "true" } else { "false" });
        }
        (data != current).then_some(data)
    }

    /// Clic droit sur une baie : son écran s'ouvre.
    pub fn open_rack(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
        let opened = open_menu(host, click)?;
        Some(if opened { InteractionResult::Success } else { InteractionResult::Fail })
    }

    /// L'état d'une baie pour son écran (données du menu), s'il a changé.
    pub fn rack_data(&self, dimension: &str, pos: [i32; 3], current: &[i32]) -> Option<Vec<i32>> {
        self.with_level(dimension, |level| {
            let id = level.engine.device_at(Pos::new(pos[0], pos[1], pos[2]))?;
            let data = rack::data(level.engine.device(id)?, level.engine.balance());
            (data != current).then_some(data)
        })
        .flatten()
    }

    /// Un clic sur une case de baie : la pile portée y entre si elle convient (un serveur dans un
    /// emplacement libre, un support à une place libre d'un serveur), sinon, main vide, ce qui y
    /// est sort dans la main avec son contenu.
    pub fn rack_action(
        &self,
        host: &mut dyn ServerHost,
        pos: [i32; 3],
        action: RackAction,
        carried: &mut Option<ItemStack>,
    ) {
        let dimension = host.dimension();
        let pos = Pos::new(pos[0], pos[1], pos[2]);
        match carried.take() {
            Some(stack) => {
                let placed = self.place_in_rack(host, dimension, pos, Some(action), &stack);
                if !placed {
                    *carried = Some(stack);
                }
            }
            None => {
                let taken = self
                    .with_level(dimension, |level| {
                        let id = level.engine.device_at(pos)?;
                        let drop = match action {
                            RackAction::Server(index) => {
                                let server = level.engine.take_server(id, index)?;
                                Drop::Server(server.kind, server.media, server.parts)
                            }
                            RackAction::Medium(index) => {
                                let (server, place) = (index / SERVER_SLOT_MEDIA, index % SERVER_SLOT_MEDIA);
                                if level.engine.compute_parts(id, server).is_some() {
                                    Drop::Part(level.engine.take_part(id, server, place)?)
                                } else {
                                    Drop::Medium(level.engine.take_medium(id, index)?)
                                }
                            }
                        };
                        level.mark_dirty();
                        Some((DropRecord::of(&drop, &level.items), drop))
                    })
                    .flatten();
                let Some((record, drop)) = taken else { return };
                match items::drop_stack(host_ref(host), &record) {
                    Some(stack) => *carried = Some(stack),
                    // Pas d'objet pour le porter : il retourne à sa place.
                    None => self.with_level(dimension, |level| {
                        if let Some(id) = level.engine.device_at(pos) {
                            let back = match (action, drop) {
                                (RackAction::Server(index), Drop::Server(kind, media, parts)) => {
                                    if kind == ServerKind::Compute {
                                        level.engine.insert_compute_server(id, index, parts).is_ok()
                                    } else {
                                        level.engine.insert_server(id, index, kind, media).is_ok()
                                    }
                                }
                                (RackAction::Medium(index), Drop::Medium(medium)) => {
                                    level.engine.insert_medium(id, index, medium).is_ok()
                                }
                                (RackAction::Medium(index), Drop::Part(part)) => level
                                    .engine
                                    .insert_part(id, index / SERVER_SLOT_MEDIA, index % SERVER_SLOT_MEDIA, part)
                                    .is_ok(),
                                _ => false,
                            };
                            debug_assert!(back, "la place vient de se libérer");
                        }
                    }).unwrap_or(()),
                }
            }
        }
    }

    /// Range une pile (un serveur, ou un support) dans la baie : à la place visée, ou à la
    /// première place libre qui convient. Vrai si elle est entrée (la pile est alors consommée).
    pub fn place_in_rack(
        &self,
        host: &mut dyn ServerHost,
        dimension: &str,
        pos: Pos,
        target: Option<RackAction>,
        stack: &ItemStack,
    ) -> bool {
        if stack.count() != 1 {
            return false;
        }
        let host_view = host_ref(host);
        if let Some(kind) = items::server_kind(host_view, stack) {
            let records = items::server_media(stack);
            let parts = items::server_parts(stack);
            return self
                .with_level(dimension, |level| {
                    let id = level.engine.device_at(pos)?;
                    let servers = level.engine.device(id)?.servers().to_vec();
                    let index = match target {
                        Some(RackAction::Server(index)) => index,
                        Some(RackAction::Medium(_)) => return None,
                        None => servers.iter().position(Option::is_none)?,
                    };
                    if kind == ServerKind::Compute {
                        level.engine.insert_compute_server(id, index, parts).ok()?;
                    } else {
                        let media = records.into_iter().map(|record| record.map(|record| record.restore(host_view, &mut level.items))).collect();
                        level.engine.insert_server(id, index, kind, media).ok()?;
                    }
                    level.mark_dirty();
                    Some(())
                })
                .flatten()
                .is_some();
        }
        if let Some(part) = items::part_kind(host_view, stack) {
            return self
                .with_level(dimension, |level| {
                    let id = level.engine.device_at(pos)?;
                    let servers = level.engine.device(id)?.servers().len();
                    let places: Vec<(usize, usize)> = match target {
                        Some(RackAction::Medium(index)) => vec![(index / SERVER_SLOT_MEDIA, index % SERVER_SLOT_MEDIA)],
                        Some(RackAction::Server(_)) => return None,
                        None => (0..servers).flat_map(|server| (0..nexus_engine::COMPUTE_PARTS).map(move |place| (server, place))).collect(),
                    };
                    let placed = places.into_iter().any(|(server, place)| level.engine.insert_part(id, server, place, part).is_ok());
                    placed.then(|| level.mark_dirty())
                })
                .flatten()
                .is_some();
        }
        let Some((family, tier)) = items::medium_kind(host_view, stack) else { return false };
        let record = MediumRecord { family, tier, contents: items::medium_contents(stack) };
        self.with_level(dimension, |level| {
            let id = level.engine.device_at(pos)?;
            let device = level.engine.device(id)?;
            let index = match target {
                Some(RackAction::Medium(index)) => index,
                Some(RackAction::Server(_)) => return None,
                None => (0..device.slots().len()).find(|&index| device.slot_usable(index) && device.slots()[index].is_none())?,
            };
            let medium = record.restore(host_view, &mut level.items);
            level.engine.insert_medium(id, index, medium).ok()?;
            level.mark_dirty();
            Some(())
        })
        .flatten()
        .is_some()
    }

    // --- Antenne satellite (spec 11.1) ------------------------------------------------------------

    pub fn set_ticket_controller(&self, controller: mod_api::TicketController) {
        let _ = self.tickets.set(controller);
    }

    /// Garde chargés (ou rend) les chunks des antennes satellite du réseau `network` : sa
    /// dimension tourne alors sans joueur, et la liaison avec elle.
    fn force_antennas(&self, host: &mut dyn ServerHost, dimension: &str, network: NetworkId, forced: bool) {
        let Some(&controller) = self.tickets.get() else { return };
        let antennas: Vec<Pos> = self
            .with_level(dimension, |level| {
                let Some(index) = level.engine.device_of_network(network) else { return Vec::new() };
                let members = level.engine.topology().network_of(index).map(|network| network.devices.clone()).unwrap_or_default();
                members
                    .into_iter()
                    .filter_map(|id| level.engine.device(id).filter(|device| device.kind() == DeviceKind::Satellite).map(|device| device.pos()))
                    .collect()
            })
            .unwrap_or_default();
        let Some(level) = host.level(dimension) else { return };
        for pos in antennas {
            if let Some(chunk) = host.chunk(level, [pos.x >> 4, pos.z >> 4]) {
                chunk.set_mod_forced(host, controller, mod_api::TicketOwner::Block([pos.x, pos.y, pos.z]), forced, false);
            }
        }
    }

    /// Relie le réseau `here` (dimension `dimension`) au réseau `there` (`other`), qui ont chacun
    /// une antenne alimentée et un serveur réseau. Les chunks des antennes restent chargés.
    pub fn link_satellite(&self, host: &mut dyn ServerHost, dimension: &str, here: NetworkId, other: &str, there: NetworkId) -> Result<(), String> {
        self.join_satellites(dimension, here, other, there)?;
        self.force_antennas(host, dimension, here, true);
        self.force_antennas(host, other, there, true);
        Ok(())
    }

    fn join_satellites(&self, dimension: &str, here: NetworkId, other: &str, there: NetworkId) -> Result<(), String> {
        let mut levels = self.levels.lock().expect("niveaux");
        let [Some(a), Some(b)] = levels.get_disjoint_mut([dimension, other]) else {
            return Err("L'autre dimension n'est pas chargée : quelqu'un doit y être.".to_owned());
        };
        let antenna = |level: &Level, network: NetworkId| level.engine.device_of_network(network).is_some_and(|id| level.engine.has_satellite(id));
        if !antenna(a, here) || !antenna(b, there) {
            return Err("Chaque réseau doit avoir une antenne satellite alimentée et un serveur réseau.".to_owned());
        }
        let end_a = SatelliteEnd { network: here, dimension: other.to_owned(), remote: there };
        let end_b = SatelliteEnd { network: there, dimension: dimension.to_owned(), remote: here };
        if a.satellites.contains(&end_a) && b.satellites.contains(&end_b) {
            return Err("Ces deux réseaux sont déjà reliés.".to_owned());
        }
        // Un bout resté d'une liaison coupée pendant que l'autre niveau dormait n'est pas doublé.
        if !a.satellites.contains(&end_a) {
            a.satellites.push(end_a);
        }
        if !b.satellites.contains(&end_b) {
            b.satellites.push(end_b);
        }
        a.dirty = true;
        b.dirty = true;
        Ok(())
    }

    /// Coupe les liaisons satellite du réseau `network`, et rend les chunks de leurs antennes ;
    /// renvoie combien.
    pub fn cut_satellites(&self, host: &mut dyn ServerHost, dimension: &str, network: NetworkId) -> usize {
        let ends = self.satellites_of(dimension, network);
        let count = self.unlink_satellites(dimension, network);
        self.force_antennas(host, dimension, network, false);
        for end in ends {
            self.force_antennas(host, &end.dimension, end.remote, false);
        }
        count
    }

    fn unlink_satellites(&self, dimension: &str, network: NetworkId) -> usize {
        let mut levels = self.levels.lock().expect("niveaux");
        let Some(here) = levels.get_mut(dimension) else { return 0 };
        let ends: Vec<SatelliteEnd> = here.satellites.iter().filter(|end| end.network == network).cloned().collect();
        here.satellites.retain(|end| end.network != network);
        here.engine.set_remote_view(network, BTreeMap::new());
        here.dirty = true;
        for end in &ends {
            if let Some(there) = levels.get_mut(end.dimension.as_str()) {
                there.satellites.retain(|other| !(other.network == end.remote && other.remote == network && other.dimension == dimension));
                there.engine.set_remote_view(end.remote, BTreeMap::new());
                there.dirty = true;
            }
        }
        ends.len()
    }

    /// Les liaisons satellite du réseau `network`.
    pub fn satellites_of(&self, dimension: &str, network: NetworkId) -> Vec<SatelliteEnd> {
        self.with_level(dimension, |level| level.satellites.iter().filter(|end| end.network == network).cloned().collect())
            .unwrap_or_default()
    }

    /// Une fois par seconde, pour un niveau : chaque réseau relié par satellite voit le stock
    /// propre de l'autre côté. Une liaison sans son bout inverse, sans antenne alimentée ou vers
    /// un niveau pas chargé ne montre rien, et ses antennes ne consomment pas.
    fn sync_satellites(&self, dimension: &'static str) {
        let mut levels = self.levels.lock().expect("niveaux");
        let Some(mut ends) = levels.get(dimension).map(|level| level.satellites.clone()) else { return };
        if ends.is_empty() {
            return;
        }
        // Chaque liaison une seule fois : un doublon compterait deux fois le stock d'en face.
        ends.sort_by(|a, b| (a.network, &a.dimension, a.remote).cmp(&(b.network, &b.dimension, b.remote)));
        ends.dedup();
        if let Some(level) = levels.get_mut(dimension)
            && level.satellites.len() != ends.len()
        {
            level.satellites = ends.clone();
            level.dirty = true;
        }
        let mut views: HashMap<NetworkId, BTreeMap<ResourceKey, u128>> = HashMap::new();
        let mut linked: HashMap<NetworkId, bool> = HashMap::new();
        for end in &ends {
            views.entry(end.network).or_default();
            let active = linked.entry(end.network).or_insert(false);
            if end.dimension == dimension {
                continue;
            }
            let [Some(here), Some(there)] = levels.get_disjoint_mut([dimension, end.dimension.as_str()]) else { continue };
            let paired = there.satellites.iter().any(|other| other.network == end.remote && other.remote == end.network && other.dimension == dimension);
            let antenna = |level: &Level, network: NetworkId| level.engine.device_of_network(network).is_some_and(|id| level.engine.has_satellite(id));
            if !paired || !antenna(here, end.network) || !antenna(there, end.remote) {
                continue;
            }
            *active = true;
            let Some(anchor) = there.engine.device_of_network(end.remote) else { continue };
            let view = views.entry(end.network).or_default();
            for (key, amount) in there.engine.own_stock(anchor) {
                let Some(identity) = there.items.identity(key).cloned() else { continue };
                let resource = there.items.resource(key).cloned();
                *view.entry(here.items.key(identity, resource)).or_insert(0) += amount;
            }
        }
        let Some(here) = levels.get_mut(dimension) else { return };
        for (network, view) in views {
            here.engine.set_remote_view(network, view);
        }
        for (network, active) in linked {
            if let Some(device) = here.engine.device_of_network(network) {
                here.engine.set_satellites_linked(device, active);
            }
        }
    }

    /// Prend jusqu'à `amount` objets `key` dans les réseaux d'autres dimensions reliés au
    /// réseau de l'appareil en `pos`, sur les deux moteurs à la fois : rien ne peut être pris
    /// deux fois. Renvoie ce qui est venu.
    fn take_remote(&self, dimension: &str, pos: Pos, key: ResourceKey, amount: u128) -> u128 {
        if amount == 0 {
            return 0;
        }
        let mut levels = self.levels.lock().expect("niveaux");
        let Some(here) = levels.get(dimension) else { return 0 };
        let Some(network) = here.engine.device_at(pos).and_then(|id| here.engine.network_id_of(id)) else { return 0 };
        let ends: Vec<SatelliteEnd> = here.satellites.iter().filter(|end| end.network == network).cloned().collect();
        let mut got = 0;
        for end in ends {
            if got == amount || end.dimension == dimension {
                continue;
            }
            let [Some(here), Some(there)] = levels.get_disjoint_mut([dimension, end.dimension.as_str()]) else { continue };
            // La vue montre ce que la liaison active laisse voir : sans vue, rien à prendre.
            let Some(identity) = here.items.identity(key).cloned() else { continue };
            let resource = here.items.resource(key).cloned();
            let remote_key = there.items.key(identity, resource);
            let Some(anchor) = there.engine.device_of_network(end.remote) else { continue };
            if !there.engine.has_satellite(anchor) || !here.engine.has_satellite(here.engine.device_of_network(network).unwrap_or(anchor)) {
                continue;
            }
            let taken = there.engine.withdraw_from(end.remote, remote_key, amount - got);
            if taken > 0 {
                there.dirty = true;
                here.dirty = true;
                got += taken;
                let left = there.engine.own_amount(anchor, remote_key);
                here.engine.update_remote_view(network, &[(key, left)]);
            }
        }
        got
    }

    /// Lance le plan du terminal de ce joueur (spec 11.1) : ce qui manque se prend dans les
    /// réseaux d'autres dimensions reliés par satellite. Les niveaux d'en face sortent un
    /// instant de la table, pour tenir tous les moteurs à la fois : rien ne peut être pris deux
    /// fois, et rien ne bouge si un ingrédient manque.
    fn launch_plan(&self, host: &mut dyn ServerHost, player: u128) {
        let dimension = host.dimension();
        let mut levels = self.levels.lock().expect("niveaux");
        let Some(here) = levels.get(dimension) else { return };
        let network = here.sessions.pos_of(player).and_then(|pos| here.engine.device_at(pos)).and_then(|id| here.engine.network_id_of(id));
        let antenna = |level: &Level, network: NetworkId| level.engine.device_of_network(network).is_some_and(|id| level.engine.has_satellite(id));
        let ends: Vec<SatelliteEnd> = match network {
            Some(network) if antenna(here, network) => {
                here.satellites.iter().filter(|end| end.network == network && end.dimension != dimension).cloned().collect()
            }
            _ => Vec::new(),
        };
        let mut far: Vec<(&'static str, Level, Vec<NetworkId>)> = Vec::new();
        for end in &ends {
            if let Some(entry) = far.iter_mut().find(|(name, ..)| *name == end.dimension) {
                entry.2.push(end.remote);
            } else if let Some((name, level)) = levels.remove_entry(end.dimension.as_str()) {
                far.push((name, level, vec![end.remote]));
            }
        }
        // Seules les liaisons actives : le bout inverse existe, et l'antenne d'en face marche.
        for (_, level, remotes) in &mut far {
            remotes.retain(|&remote| {
                let paired = level.satellites.iter().any(|end| end.network == remote && Some(end.remote) == network && end.dimension == dimension);
                paired && antenna(level, remote)
            });
            remotes.dedup();
        }
        if let (Some(here), Some(network)) = (levels.get_mut(dimension), network) {
            let mut stock = SatelliteStock {
                items: &here.items,
                sides: far.iter_mut().filter(|(.., remotes)| !remotes.is_empty()).map(|(_, level, remotes)| (level, remotes.as_slice())).collect(),
                taken: Vec::new(),
            };
            here.sessions.launch(host, &mut here.engine, &here.items, player, &mut stock);
            let left: Vec<(ResourceKey, u128)> = stock.taken.iter().map(|&key| (key, stock.available(key))).collect();
            here.engine.update_remote_view(network, &left);
            here.dirty = true;
        } else if let Some(here) = levels.get_mut(dimension) {
            here.sessions.launch(host, &mut here.engine, &here.items, player, &mut nexus_engine::NoRemote);
            here.dirty = true;
        }
        for (name, level, _) in far {
            levels.insert(name, level);
        }
    }

    // --- Smartphone (spec 10) ---------------------------------------------------------------------

    /// Clic droit avec un smartphone sur un PC : il est lié au réseau du PC, batterie pleine.
    pub fn link_phone(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
        let stack = click.stack.filter(|stack| phone::is_phone(host_ref(host), stack))?.clone();
        let dimension = host.dimension();
        let pos = Pos::new(click.pos[0], click.pos[1], click.pos[2]);
        let network = self
            .with_level(dimension, |level| level.engine.device_at(pos).and_then(|id| level.engine.network_id_of(id)))
            .flatten();
        let message = match network {
            Some(network) => {
                // La recharge se paie sur la réserve du réseau (ce qui manque à la batterie).
                let before = phone::data(&stack).filter(|data| data.network == network.0).map_or(0, |data| data.battery);
                let drawn = self
                    .with_level(dimension, |level| {
                        let pc = level.engine.device_at(pos)?;
                        Some(level.engine.draw_energy(pc, phone::BATTERY.saturating_sub(before)))
                    })
                    .flatten()
                    .unwrap_or(0);
                let battery = (before + drawn).min(phone::BATTERY);
                let data = PhoneData { network: network.0, dimension: dimension.to_owned(), battery };
                let place = ItemPlace::PlayerHand { player: click.player, hand: click.hand };
                let edited = phone::with_data(stack, &data).is_some_and(|linked| set_stack(host, &place, linked));
                if edited {
                    format!("Smartphone lié au réseau n°{}, batterie {} %.", network.0, battery * 100 / phone::BATTERY)
                } else {
                    "Le smartphone n'a pas pu être lié.".to_owned()
                }
            }
            None => "Ce PC n'a pas encore de réseau.".to_owned(),
        };
        if let Some(player) = host.player(click.player) {
            let _ = player.action_bar(host, Text::literal(message));
        }
        Some(InteractionResult::Success)
    }

    /// Clic droit en l'air avec un smartphone : son terminal s'ouvre, à portée d'une borne.
    pub fn open_phone(&self, host: &mut dyn ServerHost, player: u128, hand: Hand, stack: &ItemStack) {
        let dimension = host.dimension();
        let Some(player_ref) = host.player(player) else { return };
        let refuse = |host: &mut dyn ServerHost, message: &str| {
            let _ = player_ref.action_bar(host, Text::literal(message));
        };
        let Some(data) = phone::data(stack) else {
            return refuse(host, "Liez-le d'abord : clic droit avec sur un PC du réseau.");
        };
        if data.battery == 0 {
            return refuse(host, "Batterie vide : rechargez-le sur un PC du réseau.");
        }
        let home = NetworkId(data.network);
        let Some(network) = self.phone_network_here(&data.dimension, home, dimension) else {
            return refuse(host, "Hors de portée : son réseau est dans une autre dimension, sans liaison satellite ici.");
        };
        let Some(at) = player_ref.entity().position(host) else { return };
        let pos = Pos::new(at[0].floor() as i32, at[1].floor() as i32, at[2].floor() as i32);
        let access_point = self
            .with_level(dimension, |level| {
                let id = level.engine.access_point_for(network, pos)?;
                Some(level.engine.device(id)?.pos())
            })
            .flatten();
        let Some(access_point) = access_point else {
            return refuse(host, "Hors de portée : aucune borne Wi-Fi alimentée du réseau.");
        };
        let Some(menu) = phone::menu_key(host_ref(host)) else { return };
        let opened = player_ref.open_mod_menu(
            host,
            menu,
            Text::literal("Smartphone"),
            Vec::new(),
            Some([access_point.x, access_point.y, access_point.z]),
            MenuReplace::CloseFirst,
        );
        if !matches!(opened, Ok(Some(_))) {
            return;
        }
        self.with_level(dimension, |level| {
            if let Some(plan) = level.sessions.open(player, access_point) {
                level.engine.forget_plan(plan);
            }
        });
        programs::send(host, player, &programs::Draft::default(), programs::Notice::None);
        let phone = Phone { dimension, home, network, hand, access_point, battery: data.battery };
        self.phones.lock().expect("smartphones").insert(player, phone);
    }

    /// Un clic dans l'écran d'un smartphone ouvert, qui n'a rien déplacé (un menu sans bloc ne
    /// laisse pas la souris prendre de pile) : un clic ou maj + clic sur une pile de
    /// l'inventaire la range dans le réseau. L'emplacement 0, la case de dépôt, ne garde rien.
    pub fn phone_menu_click(&self, player: u128, slot: i32, mode: i32) {
        if !self.phones.lock().expect("smartphones").contains_key(&player) {
            return;
        }
        // `ClickType.PICKUP` et `QUICK_MOVE`.
        if slot >= 1 && (mode == 0 || mode == 1) {
            self.queue_phone(player, PhoneInput::QuickMove(slot as usize));
        }
    }

    /// Une seconde de chargeur : le smartphone lié posé dans sa case reprend jusqu'à
    /// `CHARGE_PER_SECOND` FE, pris sur la réserve du réseau. Renvoie la pile rechargée s'il y a
    /// du changement, et le pourcentage de batterie pour l'écran (-1 sans smartphone lié).
    pub fn charge_phone(&self, dimension: &str, pos: [i32; 3], stack: Option<&ItemStack>) -> (Option<ItemStack>, i32) {
        let Some(stack) = stack else { return (None, -1) };
        let Some(mut data) = phone::data(stack) else { return (None, -1) };
        let missing = phone::BATTERY.saturating_sub(data.battery);
        let drawn = if missing == 0 {
            0
        } else {
            self.with_level(dimension, |level| {
                let id = level.engine.device_at(Pos::new(pos[0], pos[1], pos[2]))?;
                Some(level.engine.draw_energy(id, missing.min(phone::CHARGE_PER_SECOND)))
            })
            .flatten()
            .unwrap_or(0)
        };
        data.battery += drawn;
        let percent = i32::try_from(data.battery * 100 / phone::BATTERY).unwrap_or(100);
        if drawn == 0 {
            return (None, percent);
        }
        (phone::with_data(stack.clone(), &data), percent)
    }

    /// Le réseau dont les bornes servent ici un smartphone lié au réseau `home` de la dimension
    /// `home_dimension` : le sien dans sa dimension ; ailleurs, un réseau d'ici relié au sien par
    /// une liaison satellite (son terminal voit alors le stock du sien).
    fn phone_network_here(&self, home_dimension: &str, home: NetworkId, here: &str) -> Option<NetworkId> {
        if home_dimension == here {
            return Some(home);
        }
        self.with_level(here, |level| {
            level.satellites.iter().find(|end| end.dimension == home_dimension && end.remote == home).map(|end| end.network)
        })
        .flatten()
    }

    /// Une action reçue d'un smartphone : elle attend le tick du niveau de son joueur.
    pub fn queue_phone_action(&self, player: u128, action: i32) {
        self.queue_phone(player, PhoneInput::Action(action));
    }

    fn queue_phone(&self, player: u128, input: PhoneInput) {
        let mut actions = self.phone_actions.lock().expect("actions des smartphones");
        // Un client qui en envoie trop ne remplit pas la mémoire du serveur.
        if actions.len() < 1_024 {
            actions.push((player, input));
        }
    }

    /// Au tick d'un niveau : les actions de ses smartphones, puis chaque seconde leur batterie
    /// et leur portée.
    fn run_phones(&self, host: &mut dyn ServerHost, dimension: &'static str, second: bool) {
        let phones: Vec<(u128, Phone)> = self
            .phones
            .lock()
            .expect("smartphones")
            .iter()
            .filter(|(_, phone)| phone.dimension == dimension)
            .map(|(&player, phone)| (player, phone.clone()))
            .collect();
        let actions: Vec<(u128, PhoneInput)> = {
            let mut queued = self.phone_actions.lock().expect("actions des smartphones");
            let (mine, others): (Vec<_>, Vec<_>) = queued.drain(..).partition(|(player, _)| phones.iter().any(|(p, _)| p == player));
            // Une action sans smartphone ouvert (fermé entre-temps) ne vaut plus rien.
            *queued = others.into_iter().filter(|(player, _)| self.phones.lock().expect("smartphones").contains_key(player)).collect();
            mine
        };
        for (player, input) in actions {
            let Some((_, phone)) = phones.iter().find(|(p, _)| *p == player) else { continue };
            match input {
                PhoneInput::Action(action) => self.phone_action(host, player, phone.access_point, action),
                PhoneInput::QuickMove(slot) => self.phone_quick_move(host, player, phone.access_point, slot),
            }
        }
        if !second {
            return;
        }
        for (player, phone) in phones {
            if let Some(message) = self.check_phone(host, player, &phone) {
                if let Some(player_ref) = host.player(player) {
                    if let Some(menu) = player_ref.container_menu(host_ref(host)) {
                        menu.close_container(host);
                    }
                    let _ = player_ref.action_bar(host, Text::literal(message));
                }
                self.close_terminal(player);
            }
        }
    }

    /// Une seconde de smartphone : la batterie baisse, la borne doit couvrir le joueur (la plus
    /// proche prend le relais). Renvoie pourquoi il se ferme, s'il se ferme.
    fn check_phone(&self, host: &mut dyn ServerHost, player: u128, phone: &Phone) -> Option<&'static str> {
        let place = ItemPlace::PlayerHand { player, hand: phone.hand };
        let held = place.stack(host).filter(|stack| phone::is_phone(host_ref(host), stack));
        let Some(held) = held else { return Some("Smartphone rangé : terminal fermé.") };
        let Some(mut data) = phone::data(&held).filter(|data| data.network == phone.home.0) else {
            return Some("Smartphone rangé : terminal fermé.");
        };
        data.battery = phone.battery.min(data.battery).saturating_sub(phone::DRAIN_PER_SECOND);
        if let Some(updated) = phone::with_data(held, &data) {
            set_stack(host, &place, updated);
        }
        if let Some(open) = self.phones.lock().expect("smartphones").get_mut(&player) {
            open.battery = data.battery;
        }
        if data.battery == 0 {
            return Some("Batterie vide : rechargez-le sur un PC du réseau.");
        }
        let at = host.player(player).and_then(|player| player.entity().position(host_ref(host)))?;
        let pos = Pos::new(at[0].floor() as i32, at[1].floor() as i32, at[2].floor() as i32);
        let access_point = self
            .with_level(phone.dimension, |level| {
                let id = level.engine.access_point_for(phone.network, pos)?;
                Some(level.engine.device(id)?.pos())
            })
            .flatten();
        match access_point {
            None => Some("Hors de portée Wi-Fi : terminal fermé."),
            Some(access_point) => {
                if access_point != phone.access_point {
                    self.with_level(phone.dimension, |level| level.sessions.retarget(player, access_point));
                    if let Some(open) = self.phones.lock().expect("smartphones").get_mut(&player) {
                        open.access_point = access_point;
                    }
                }
                None
            }
        }
    }

    /// Une action du terminal d'un smartphone. Ce qu'on prend va droit dans l'inventaire : dans
    /// un menu sans bloc, la souris ne porte rien (les clics sur l'inventaire reviennent au mod),
    /// et l'on range une pile en cliquant dessus.
    fn phone_action(&self, host: &mut dyn ServerHost, player: u128, access_point: Pos, action: i32) {
        let Some(action) = Action::from_id(action) else { return };
        if matches!(action, Action::Deposit) {
            return;
        }
        let mut taken = None;
        self.terminal_action(host, player, [access_point.x, access_point.y, access_point.z], action, &mut taken);
        if let Some(stack) = taken {
            self.give_or_return(host, player, access_point, stack);
        }
    }

    /// Un clic sur une pile de l'inventaire dans l'écran du smartphone : elle entre dans le
    /// réseau, à la cadence de la borne ; ce qui n'entre pas reste à sa place.
    fn phone_quick_move(&self, host: &mut dyn ServerHost, player: u128, access_point: Pos, slot: usize) {
        let Some(menu) = host.player(player).and_then(|player| player.container_menu(host_ref(host))) else { return };
        let place = ItemPlace::MenuSlot { menu, slot };
        let Some(stack) = place.stack(host) else { return };
        let resource = ItemResource::of(&stack);
        let count = stack.count();
        let taken: Result<u32, ()> = host.transaction(|host, tx| {
            let taken = place.extract(host, tx, &resource, count);
            if taken == count { Ok(taken) } else { Err(()) }
        });
        if taken != Ok(count) {
            return;
        }
        let Some(left) = self.deposit(host, [access_point.x, access_point.y, access_point.z], stack) else { return };
        let back = left.count();
        let put: Result<u32, ()> = host.transaction(|host, tx| Ok(place.insert(host, tx, &resource, back)));
        if put.unwrap_or(0) < back {
            let mut rest = left;
            if rest.set_count(back - put.unwrap_or(0)).is_ok() {
                self.give_or_return(host, player, access_point, rest);
            }
        }
    }

    /// Donne une pile au joueur ; ce qu'il ne peut pas recevoir retourne dans le réseau, et ce
    /// que le réseau ne reprend pas tombe à ses pieds. Rien ne se perd.
    fn give_or_return(&self, host: &mut dyn ServerHost, player: u128, access_point: Pos, stack: ItemStack) {
        let Some(player_ref) = host.player(player) else { return };
        if player_ref.give_stack(host, stack.clone()).is_ok() {
            return;
        }
        let dimension = host.dimension();
        let resource = ItemResource::of(&stack);
        let count = stack.count();
        let back = items::identity(host_ref(host), &resource)
            .and_then(|identity| {
                self.with_level(dimension, |level| {
                    let id = level.engine.device_at(access_point)?;
                    let key = level.items.key(identity, Some(resource));
                    level.mark_dirty();
                    Some(level.engine.put_back(id, key, u128::from(count)))
                })
            })
            .flatten()
            .unwrap_or(0);
        let left = count - u32::try_from(back).unwrap_or(count);
        let mut rest = stack;
        if left > 0
            && rest.set_count(left).is_ok()
            && let Some(at) = player_ref.entity().position(host_ref(host))
            && let Some(level) = host.level(dimension)
        {
            let _ = level.spawn_item(host, at[0], at[1], at[2], rest, 10);
        }
    }

    /// Le joueur a fermé un menu : s'il regardait un terminal (ou son smartphone), sa session
    /// s'arrête.
    pub fn close_terminal(&self, player: u128) {
        self.phones.lock().expect("smartphones").remove(&player);
        for level in self.levels.lock().expect("niveaux").values_mut() {
            if let Some(plan) = level.sessions.close(player) {
                level.engine.forget_plan(plan);
            }
        }
    }

    /// Fait entrer une pile dans le réseau par le PC en `pos`, à sa cadence. Renvoie ce qui n'est
    /// pas entré.
    pub fn deposit(&self, host: &mut dyn ServerHost, pos: [i32; 3], mut stack: ItemStack) -> Option<ItemStack> {
        let dimension = host.dimension();
        let pos = Pos::new(pos[0], pos[1], pos[2]);
        let count = stack.count();
        let resource = ItemResource::of(&stack);
        let identity = items::identity(host_ref(host), &resource);
        let accepted = identity
            .and_then(|identity| {
                self.with_level(dimension, |level| {
                    let id = level.engine.device_at(pos)?;
                    let key = level.items.key(identity, Some(resource));
                    let accepted = level.engine.put_now(id, key, u128::from(count));
                    if accepted > 0 {
                        level.mark_dirty();
                    }
                    Some(accepted)
                })
            })
            .flatten()
            .unwrap_or(0);
        let left = count - u32::try_from(accepted).expect("au plus la pile");
        if left == 0 {
            return None;
        }
        let _ = stack.set_count(left);
        Some(stack)
    }

    /// Un clic dans la grille du terminal (spec 10). Avec une pile portée par la souris, quel que
    /// soit le clic, la pile entre dans le réseau ; sinon, le clic prend des objets du type visé.
    /// Retraits et dépôts sont immédiats, à la cadence du PC (une pile d'avance).
    pub fn terminal_action(
        &self,
        host: &mut dyn ServerHost,
        player: u128,
        pos: [i32; 3],
        action: Action,
        carried: &mut Option<ItemStack>,
    ) {
        if matches!(action, Action::DraftCell(_) | Action::ClearDraft | Action::Write | Action::ToggleMode | Action::NextChance | Action::NextMaxTries) {
            self.program_action(host, player, action, carried.as_ref());
            return;
        }
        // L'onglet partage (spec 11.2) : les commandes `/nexus share`, à la souris. La pile
        // portée reste sur la souris.
        if let Action::Share(op, arg) = action {
            let dimension = host.dimension();
            let at = Pos::new(pos[0], pos[1], pos[2]);
            let (message, code) = crate::sharing::screen_action(self, host, player, dimension, at, op, arg, carried.as_ref());
            self.with_level(dimension, |level| level.sessions.share_notice(player, message, code));
            return;
        }
        if action == Action::Launch {
            self.launch_plan(host, player);
            return;
        }
        if matches!(action, Action::Select(_) | Action::Compute(_) | Action::CancelOrder(_) | Action::ContinueOrder(_)) {
            self.with_level(host.dimension(), |level| {
                level.sessions.craft_action(host, &mut level.engine, &level.items, player, action);
                level.mark_dirty();
            });
            return;
        }
        if let Some(stack) = carried.take() {
            *carried = self.deposit(host, pos, stack);
            return;
        }
        let dimension = host.dimension();
        let pos = Pos::new(pos[0], pos[1], pos[2]);
        let (key, half) = match action {
            Action::Deposit
            | Action::DraftCell(_)
            | Action::ClearDraft
            | Action::Write
            | Action::ToggleMode
            | Action::NextChance
            | Action::NextMaxTries
            | Action::Select(_)
            | Action::Compute(_)
            | Action::Launch
            | Action::CancelOrder(_)
            | Action::ContinueOrder(_)
            | Action::Share(..) => return,
            Action::TakeStack(key) | Action::TakeToInventory(key) => (ResourceKey(key), false),
            Action::TakeHalf(key) => (ResourceKey(key), true),
        };
        let Some(resource) = self.with_level(dimension, |level| level.items.resource(key).cloned()).flatten() else {
            return;
        };
        let max = host.max_stack_size(resource.as_stack().item()).unwrap_or(64).max(1);
        // La pile se prépare avant de prendre quoi que ce soit : rien ne sort sans place où aller.
        let Some(mut stack) = resource.to_stack(max) else { return };
        let taken = self
            .with_level(dimension, |level| {
                let id = level.engine.device_at(pos)?;
                let want = if half {
                    level.engine.network_amount(id, key).min(u128::from(max)).div_ceil(2)
                } else {
                    u128::from(max)
                };
                let taken = level.engine.take_now(id, key, want);
                level.mark_dirty();
                Some((taken, want))
            })
            .flatten()
            .unwrap_or((0, 0));
        // Ce qui manque ici se prend dans l'autre dimension, par l'antenne satellite.
        let (taken, want) = taken;
        let taken = if taken < want { taken + self.take_remote(dimension, pos, key, want - taken) } else { taken };
        let Ok(taken) = u32::try_from(taken) else { return };
        if taken == 0 || stack.set_count(taken).is_err() {
            return;
        }
        if let Action::TakeToInventory(_) = action {
            let given = host.player(player).is_some_and(|target| target.give_stack(host, stack.clone()).is_ok());
            if !given {
                // Le joueur ne peut rien recevoir : la pile retourne dans le réseau, et ce que le
                // réseau ne reprend pas tombe devant le PC. Rien ne se perd.
                let back = self
                    .with_level(dimension, |level| {
                        let id = level.engine.device_at(pos)?;
                        Some(level.engine.put_back(id, key, u128::from(taken)))
                    })
                    .flatten()
                    .unwrap_or(0);
                let left = taken - u32::try_from(back).expect("au plus la pile");
                if left > 0 && stack.set_count(left).is_ok() {
                    let (x, y, z) = (f64::from(pos.x) + 0.5, f64::from(pos.y) + 1.2, f64::from(pos.z) + 0.5);
                    if let Some(level) = host.level(dimension) {
                        let _ = level.spawn_item(host, x, y, z, stack, 10);
                    }
                }
            }
        } else {
            *carried = Some(stack);
        }
    }

    /// Clic droit main vide sur un lecteur : le dernier support occupé revient au joueur.
    pub fn eject_medium(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
        let dimension = host.dimension();
        let pos = Pos::new(click.pos[0], click.pos[1], click.pos[2]);
        let taken = self.with_level(dimension, |level| {
            let id = level.engine.device_at(pos)?;
            let index = level.engine.device(id)?.slots().iter().rposition(Option::is_some)?;
            level.mark_dirty();
            level.engine.take_medium(id, index)
        });
        let Some(Some(medium)) = taken else {
            return None;
        };
        self.give_back(host, click.player, dimension, Drop::Medium(medium));
        Some(InteractionResult::Success)
    }

    /// Donne un support au joueur ; s'il ne peut pas le recevoir, le support tombe au sol plus
    /// tard avec les autres supports en attente.
    fn give_back(&self, host: &mut dyn ServerHost, uuid: u128, dimension: &str, drop: Drop) {
        let record = self.with_level(dimension, |level| DropRecord::of(&drop, &level.items));
        let given = record
            .as_ref()
            .and_then(|record| items::drop_stack(host_ref(host), record))
            .zip(host.player(uuid))
            .is_some_and(|(stack, player)| player.give_stack(host, stack).is_ok());
        if !given {
            let pos = host
                .player(uuid)
                .and_then(|player| player.entity().block_position(host_ref(host)))
                .map_or(Pos::new(0, 0, 0), |[x, y, z]| Pos::new(x, y, z));
            self.with_level(dimension, |level| {
                level.drops.push((pos, drop));
                level.mark_dirty();
            });
        }
    }

    /// La clé d'un objet du jeu dans la table du niveau.
    pub fn item_key(&self, host: &mut dyn ServerHost, dimension: &str, resource: &ItemResource) -> Option<ResourceKey> {
        let identity = items::identity(host_ref(host), resource)?;
        self.with_level(dimension, |level| level.items.key(identity, Some(resource.clone())))
    }
}

/// Les inventaires que voit le moteur : ceux des joueurs (seulement le sac et la barre, 0 à 35,
/// jamais l'armure ni la seconde main) et ceux que regardent les ports (toutes leurs cases, par
/// la face tournée vers le port).
struct GameInventories<'a> {
    host: &'a mut dyn ServerHost,
    players: &'a HashMap<ExternalId, u128>,
    ports: &'a HashMap<ExternalId, PortTarget>,
    items: &'a mut ItemTable,
}

const BAG: std::ops::Range<usize> = 0..36;

type ItemHandler = Capability<dyn ResourceHandler<ItemResource>>;

impl GameInventories<'_> {
    /// L'inventaire et ses cases.
    fn handler(&mut self, inventory: ExternalId) -> Option<(ItemHandler, std::ops::Range<usize>)> {
        if let Some(&uuid) = self.players.get(&inventory) {
            let player = self.host.player(uuid)?;
            let handler = player.entity().capability(self.host, &ENTITY_ITEMS, ())?;
            return Some((handler, BAG));
        }
        let target = *self.ports.get(&inventory)?;
        let level = self.host.level(self.host.dimension())?;
        let handler = level.capability(self.host, &ITEMS, target.pos, target.side)?;
        let size = handler.size(self.host);
        Some((handler, 0..size))
    }

    fn open(&mut self, inventory: ExternalId, key: ResourceKey) -> Option<(ItemHandler, std::ops::Range<usize>, ItemResource)> {
        let resource = self.items.resource(key)?.clone();
        let (handler, slots) = self.handler(inventory)?;
        Some((handler, slots, resource))
    }

    /// La clé d'un objet trouvé dans un inventaire.
    fn key_of(&mut self, resource: &ItemResource) -> Option<ResourceKey> {
        let identity = items::identity(host_ref(self.host), resource)?;
        Some(self.items.key(identity, Some(resource.clone())))
    }
}

fn clamp(amount: u128) -> u32 {
    u32::try_from(amount).unwrap_or(u32::MAX)
}

/// `key` répond-il à cette règle de filtre ? Le mod se lit dans l'identifiant de l'objet, le tag
/// dans les tags du jeu.
fn rule_matches(host: &dyn Host, items: &ItemTable, rule: &FilterRule, key: ResourceKey) -> bool {
    match &rule.mode {
        MatchMode::Exact => rule.key == key,
        MatchMode::Mod => {
            let namespace = |key| items.name(key).split_once(':').map(|(ns, _)| ns.to_owned());
            namespace(rule.key).is_some_and(|ns| namespace(key) == Some(ns))
        }
        MatchMode::Tag(name) => {
            let Some(resource) = items.resource(key) else { return false };
            let Some(tag) = Identifier::parse(name).ok().and_then(|id| host.tags().key(&id)) else { return false };
            host.tags().is_in_tag(resource.item(), tag) == Some(true)
        }
    }
}

impl Externals for GameInventories<'_> {
    fn available(&mut self, inventory: ExternalId, key: ResourceKey, max: u128) -> u128 {
        let Some((handler, slots, resource)) = self.open(inventory, key) else { return 0 };
        let mut total = 0u128;
        for index in slots {
            if handler.resource(self.host, index).as_ref() == Some(&resource) {
                total += u128::from(handler.amount(self.host, index));
            }
        }
        total.min(max)
    }

    fn space(&mut self, inventory: ExternalId, key: ResourceKey, max: u128) -> u128 {
        let Some((handler, slots, resource)) = self.open(inventory, key) else { return 0 };
        let want = clamp(max);
        // Essai à blanc : la transaction est annulée.
        let trial: Result<(), u32> = self.host.transaction(|host, tx| {
            let mut fitted = 0u32;
            for index in slots {
                if fitted < want {
                    fitted += handler.insert(host, tx, index, &resource, want - fitted);
                }
            }
            Err(fitted)
        });
        trial.err().map_or(0, u128::from)
    }

    fn take(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128 {
        let Some((handler, slots, resource)) = self.open(inventory, key) else { return 0 };
        let want = clamp(amount);
        let taken: Result<u32, ()> = self.host.transaction(|host, tx| {
            let mut taken = 0u32;
            for index in slots {
                if taken < want {
                    taken += handler.extract(host, tx, index, &resource, want - taken);
                }
            }
            Ok(taken)
        });
        taken.map_or(0, u128::from)
    }

    fn put(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128 {
        let Some((handler, slots, resource)) = self.open(inventory, key) else { return 0 };
        let want = clamp(amount);
        let put: Result<u32, ()> = self.host.transaction(|host, tx| {
            let mut put = 0u32;
            for index in slots {
                if put < want {
                    put += handler.insert(host, tx, index, &resource, want - put);
                }
            }
            Ok(put)
        });
        put.map_or(0, u128::from)
    }

    /// Les objets qu'on peut sortir de l'inventaire (un essai à blanc par case : une case de
    /// combustible ou de résultat qui refuse ne bloque pas le port), regroupés par type.
    fn offered(&mut self, inventory: ExternalId, filter: &PortFilter) -> Vec<(ResourceKey, u128)> {
        let Some((handler, slots)) = self.handler(inventory) else { return Vec::new() };
        let mut found: Vec<(ResourceKey, u128)> = Vec::new();
        let mut known: Vec<(ItemResource, ResourceKey)> = Vec::new();
        for index in slots {
            let Some(resource) = handler.resource(self.host, index) else { continue };
            let amount = handler.amount(self.host, index);
            if amount == 0 {
                continue;
            }
            let extractable: Result<(), u32> =
                self.host.transaction(|host, tx| Err(handler.extract(host, tx, index, &resource, amount)));
            let amount = extractable.err().unwrap_or(0);
            if amount == 0 {
                continue;
            }
            let key = match known.iter().find(|(seen, _)| *seen == resource) {
                Some(&(_, key)) => key,
                None => {
                    let Some(key) = self.key_of(&resource) else { continue };
                    known.push((resource, key));
                    key
                }
            };
            match found.iter_mut().find(|(seen, _)| *seen == key) {
                Some(entry) => entry.1 += u128::from(amount),
                None => found.push((key, u128::from(amount))),
            }
        }
        let host: &dyn Host = &*self.host;
        let items: &ItemTable = self.items;
        found.retain(|&(key, _)| filter.allows(key, |rule, key| rule_matches(host, items, rule, key)));
        found
    }
}

/// La façon de comparer qui suit celle de `rule` : l'objet exact, tout son mod, puis chacun de
/// ses tags par ordre alphabétique, et de nouveau l'objet exact.
fn next_mode(host: &dyn Host, items: &ItemTable, rule: &FilterRule) -> MatchMode {
    let mut tags: Vec<String> = items
        .resource(rule.key)
        .and_then(|resource| host.tags().item_tags(resource.item()))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|tag| host.tags().name(tag).map(|name| name.to_string()))
        .collect();
    tags.sort();
    match &rule.mode {
        MatchMode::Exact => MatchMode::Mod,
        MatchMode::Mod => tags.first().cloned().map_or(MatchMode::Exact, MatchMode::Tag),
        MatchMode::Tag(current) => {
            let next = tags.iter().position(|tag| tag == current).and_then(|index| tags.get(index + 1));
            next.cloned().map_or(MatchMode::Exact, MatchMode::Tag)
        }
    }
}

/// Ouvre le menu du bloc cliqué pour ce joueur. `None` si rien ne peut s'ouvrir.
fn open_menu(host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<bool> {
    let player = host.player(click.player)?;
    let level = host.level(host.dimension())?;
    let entity = host.block_entity(level, click.pos)?;
    Some(matches!(player.open_menu(host, entity), Ok(true)))
}

/// Le stock des réseaux d'autres dimensions reliés par satellite, pour un lancement : leurs
/// niveaux sont tenus en même temps que celui du joueur.
struct SatelliteStock<'a> {
    /// Les objets du niveau du joueur, pour traduire ses clés.
    items: &'a ItemTable,
    /// Chaque niveau d'en face, et ses réseaux reliés.
    sides: Vec<(&'a mut Level, &'a [NetworkId])>,
    /// Les objets pris (clés d'ici), pour mettre la vue à jour.
    taken: Vec<ResourceKey>,
}

impl RemoteStock for SatelliteStock<'_> {
    fn available(&self, key: ResourceKey) -> u128 {
        let Some(identity) = self.items.identity(key) else { return 0 };
        let mut total = 0;
        for (level, remotes) in &self.sides {
            let Some(remote_key) = level.items.find(identity) else { continue };
            for &remote in *remotes {
                if let Some(device) = level.engine.device_of_network(remote) {
                    total += level.engine.own_amount(device, remote_key);
                }
            }
        }
        total
    }

    fn take(&mut self, key: ResourceKey, amount: u128) -> u128 {
        let Some(identity) = self.items.identity(key) else { return 0 };
        let mut got = 0;
        for (level, remotes) in &mut self.sides {
            let Some(remote_key) = level.items.find(identity) else { continue };
            for &remote in *remotes {
                if got == amount {
                    break;
                }
                let taken = level.engine.withdraw_from(remote, remote_key, amount - got);
                if taken > 0 {
                    level.dirty = true;
                    got += taken;
                }
            }
        }
        if got > 0 {
            self.taken.push(key);
        }
        got
    }
}
