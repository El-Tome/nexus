//! L'état sauvegardable du moteur, en données simples (sans format imposé).
//!
//! La couche de jeu l'écrit avec ses Attachments et traduit chaque [`ResourceKey`], qui ne vaut
//! que pour la session, en identité d'objet durable. Les transferts en cours ne sont pas
//! sauvegardés : ce qui n'a pas encore bougé est resté dans sa source, rien ne se perd. Les lots
//! de l'autocraft sont repliés dans leur commande : ce qu'ils portent revient dans sa RAM.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::balance::{Balance, Tier};
use crate::craft::{Part, Program};
use crate::engine::{Cooler, Device, Engine, Link, LinkId, Order, OrderId, OrderState, OrderStep, Rule, SavedMachineLot};
use crate::medium::{Medium, MediumFamily, ServerKind};
use crate::port::{PortFilter, Side};
use crate::resource::ResourceKey;
use crate::topology::{CableKind, DeviceId, DeviceKind, NetworkId, Pos};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EngineState {
    pub cables: Vec<(Pos, CableKind)>,
    pub devices: Vec<SavedDevice>,
    /// Prochain identifiant d'appareil : les identifiants ne sont jamais réutilisés.
    pub next_device: u64,
    /// Prochain identifiant de réseau.
    pub next_network: u64,
    /// Les commandes de l'autocraft.
    pub orders: Vec<SavedOrder>,
    /// Les liens entre réseaux d'amis, et le prochain identifiant de lien.
    pub links: Vec<(LinkId, Link)>,
    pub next_link: u64,
}

/// Une commande sauvegardée, ses lots repliés.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedOrder {
    pub id: OrderId,
    pub target: (ResourceKey, u128),
    /// La baie et l'emplacement de son serveur de calcul.
    pub rack: DeviceId,
    pub server: usize,
    pub ram: u128,
    /// Ce que sa RAM garde.
    pub held: Vec<(ResourceKey, u128)>,
    pub steps: Vec<SavedStep>,
    pub cancelled: bool,
    /// Ses lots d'automate encore dehors : leurs ingrédients sont dans la machine.
    pub machine_lots: Vec<SavedMachineLot>,
}

/// Une étape de commande sauvegardée : son programme, ses exécutions pas encore envoyées, et
/// pour un craft à probabilité, ce qu'elle doit obtenir, ce qu'elle a obtenu et ses essais.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedStep {
    pub program: Program,
    pub waiting: u128,
    pub needed: u128,
    pub made: u128,
    pub tries: u128,
    pub planned: u128,
    pub extra: u128,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedDevice {
    pub id: DeviceId,
    pub pos: Pos,
    pub kind: DeviceKind,
    pub priority: i32,
    pub energy: u64,
    pub network_id: Option<NetworkId>,
    pub slots: Vec<Option<SavedMedium>>,
    /// Les serveurs d'une baie, par emplacement ; vide pour les autres appareils.
    pub servers: Vec<Option<ServerKind>>,
    /// Le côté et le filtre d'un port.
    pub port: Option<SavedPort>,
    /// Les pièces des serveurs de calcul d'une baie, à leur place.
    pub parts: Vec<Option<Part>>,
    /// Les programmes des clés USB d'un fabricateur ou d'un automate.
    pub programs: Vec<Option<Program>>,
    /// Le côté où est la machine d'un automate, et son mode « attendre qu'elle soit vide ».
    pub automate: Option<(Side, bool)>,
    /// Les règles d'un planificateur.
    pub rules: Vec<Rule>,
    /// Les modules d'un échangeur.
    pub coolers: Vec<Option<Cooler>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedPort {
    pub face: Side,
    pub filter: PortFilter,
    /// Un port de sortie qui commande ce qui manque.
    pub auto_order: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedMedium {
    pub family: MediumFamily,
    pub tier: Tier,
    pub contents: Vec<(ResourceKey, u128)>,
}

impl SavedMedium {
    pub fn of(medium: &Medium) -> Self {
        SavedMedium { family: medium.family(), tier: medium.tier(), contents: medium.contents().collect() }
    }

    pub fn restore(&self) -> Medium {
        Medium::with_contents(self.family, self.tier, self.contents.iter().copied())
    }
}

/// Une sauvegarde incohérente : le moteur refuse de la charger plutôt que de deviner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateError {
    /// Deux éléments au même bloc.
    Overlap(Pos),
    /// Deux appareils avec le même identifiant.
    DuplicateDevice(DeviceId),
    /// Un appareil avec plus de supports que d'emplacements. Les supports en trop sont rendus
    /// dans l'erreur pour que la couche de jeu les fasse tomber au sol plutôt que de les perdre.
    TooManySlots(DeviceId, Vec<SavedMedium>),
    /// Des pièces ou des programmes sans place : rendus de même.
    TooManyParts(DeviceId, Vec<Part>, Vec<Program>),
    /// Une commande dont le serveur de calcul n'existe plus : ce qu'elle gardait est rendu.
    OrphanOrder(OrderId, Vec<(ResourceKey, u128)>),
}

impl Engine {
    /// L'état à sauvegarder.
    pub fn state(&self) -> EngineState {
        let (next_device, next_network) = self.counters();
        EngineState {
            links: self.links().map(|(id, link)| (id, link.clone())).collect(),
            next_link: self.link_counter(),
            cables: {
                let mut cables: Vec<(Pos, CableKind)> = self.cables().collect();
                cables.sort_by_key(|(pos, _)| *pos);
                cables
            },
            devices: self
                .devices()
                .map(|(id, device)| SavedDevice {
                    id,
                    pos: device.pos(),
                    kind: device.kind(),
                    priority: device.priority(),
                    energy: device.energy(),
                    network_id: device.network_id(),
                    slots: device.slots().iter().map(|slot| slot.as_ref().map(SavedMedium::of)).collect(),
                    servers: device.servers().to_vec(),
                    port: device.port().map(|port| SavedPort { face: port.face(), filter: port.filter().clone(), auto_order: port.auto_order() }),
                    parts: device.parts().to_vec(),
                    programs: device.programs().to_vec(),
                    automate: device.automate().map(|config| (config.face, config.wait_empty)),
                    rules: self.scheduler(id).map(|scheduler| scheduler.rules().to_vec()).unwrap_or_default(),
                    coolers: device.coolers().to_vec(),
                })
                .collect(),
            next_device,
            next_network,
            orders: self
                .saved_orders()
                .into_iter()
                .map(|(id, order, machine_lots)| {
                    let (rack, server) = order.server();
                    SavedOrder {
                        id,
                        target: order.target(),
                        rack,
                        server,
                        ram: order.ram(),
                        held: order.held().collect(),
                        steps: order
                            .steps()
                            .iter()
                            .map(|step| SavedStep {
                                program: step.program.clone(),
                                waiting: step.waiting,
                                needed: step.needed,
                                made: step.made,
                                tries: step.tries,
                                planned: step.planned,
                                extra: step.extra,
                            })
                            .collect(),
                        cancelled: order.state() == OrderState::Cancelled,
                        machine_lots,
                    }
                })
                .collect(),
        }
    }

    /// Recharge un état sauvegardé.
    pub fn from_state(balance: Balance, state: EngineState) -> Result<Engine, StateError> {
        let mut taken = HashSet::new();
        for &(pos, _) in &state.cables {
            if !taken.insert(pos) {
                return Err(StateError::Overlap(pos));
            }
        }
        let mut devices = BTreeMap::new();
        let mut occupied = HashMap::new();
        let mut next_device = state.next_device;
        let mut rules: Vec<(DeviceId, Vec<Rule>)> = Vec::new();
        let mut auto_orders: Vec<DeviceId> = Vec::new();
        for saved in state.devices {
            if !taken.insert(saved.pos) {
                return Err(StateError::Overlap(saved.pos));
            }
            if devices.contains_key(&saved.id) {
                return Err(StateError::DuplicateDevice(saved.id));
            }
            let capacity = balance.slots(saved.kind);
            let mut servers = vec![None; balance.rack_servers(saved.kind)];
            let mut extra = Vec::new();
            for (index, server) in saved.servers.into_iter().enumerate() {
                if let (Some(server), Some(place)) = (server, servers.get_mut(index)) {
                    *place = Some(server);
                }
            }
            // Un support à une place qui n'existe pas (plus de serveur, plus d'emplacement) est
            // rendu plutôt que perdu.
            let shape = Device::restored(saved.kind, saved.pos, 0, vec![None; capacity], servers.clone(), 0, None);
            let mut slots: Vec<Option<Medium>> = vec![None; capacity];
            for (index, medium) in saved.slots.into_iter().enumerate() {
                match medium {
                    Some(medium) if shape.slot_usable(index) => slots[index] = Some(medium.restore()),
                    Some(medium) => extra.push(medium),
                    None => {}
                }
            }
            if !extra.is_empty() {
                return Err(StateError::TooManySlots(saved.id, extra));
            }
            next_device = next_device.max(saved.id.0 + 1);
            occupied.insert(saved.pos, saved.id);
            // Chaque appareil garde au plus sa capacité (un onduleur, une baie et ses modules).
            let shape = Device::restored(saved.kind, saved.pos, 0, Vec::new(), servers.clone(), 0, None);
            let energy = saved.energy.min(shape.capacity(&balance));
            let mut device = Device::restored(saved.kind, saved.pos, saved.priority, slots, servers, energy, saved.network_id);
            if let Some(port) = saved.port {
                if port.auto_order {
                    auto_orders.push(saved.id);
                }
                device = device.with_port(port.face, port.filter);
            }
            let device = match saved.automate {
                Some((face, wait_empty)) => device.with_automate(face, wait_empty),
                None => device,
            };
            let device = device.with_coolers(saved.coolers);
            let (device, extra_parts, extra_programs) = device.with_craft(saved.parts, saved.programs);
            if !extra_parts.is_empty() || !extra_programs.is_empty() {
                return Err(StateError::TooManyParts(saved.id, extra_parts, extra_programs));
            }
            if !saved.rules.is_empty() {
                rules.push((saved.id, saved.rules));
            }
            devices.insert(saved.id, device);
        }
        for order in &state.orders {
            let compute = devices
                .get(&order.rack)
                .and_then(|rack| rack.servers().get(order.server).copied().flatten())
                == Some(crate::medium::ServerKind::Compute);
            if !compute {
                return Err(StateError::OrphanOrder(order.id, order.held.clone()));
            }
        }
        let cables: HashMap<Pos, CableKind> = state.cables.into_iter().collect();
        let used_networks = devices.values().filter_map(Device::network_id).map(|id| id.0 + 1).max();
        let next_network = state.next_network.max(used_networks.unwrap_or(1));
        let mut engine = Engine::restored(balance, cables, devices, occupied, next_device.max(1), next_network);
        for (id, rules) in rules {
            engine.restore_rules(id, rules);
        }
        for id in auto_orders {
            engine.restore_port_auto_order(id, true);
        }
        for order in state.orders {
            let held: BTreeMap<ResourceKey, u128> = order.held.into_iter().filter(|(_, amount)| *amount > 0).collect();
            let steps = order
                .steps
                .into_iter()
                .map(|step| OrderStep {
                    program: step.program,
                    waiting: step.waiting,
                    running: 0,
                    needed: step.needed,
                    made: step.made,
                    tries: step.tries,
                    planned: step.planned,
                    extra: step.extra,
                })
                .collect();
            let restored = Order::restored(order.target, order.rack, order.server, order.ram, held, steps, order.cancelled, 0);
            engine.restore_order(order.id, restored, order.machine_lots);
        }
        for (id, link) in state.links {
            engine.restore_link(id, link);
        }
        engine.set_link_counter(state.next_link);
        Ok(engine)
    }
}
