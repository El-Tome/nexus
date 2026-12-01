//! Formation du réseau : composantes connexes, longueur de cuivre et identifiants (spec 1.1, 1.2).
//!
//! Le calcul part d'une vue figée des câbles et des appareils et ne touche à rien d'autre : il
//! peut tourner sur un worker (conception, « Topologie »).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use crate::balance::{Balance, Tier};

/// Position d'un bloc dans un niveau.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl Pos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Pos { x, y, z }
    }

    /// Les six voisins, toujours dans le même ordre : le moteur est déterministe.
    pub const fn neighbors(self) -> [Pos; 6] {
        let Pos { x, y, z } = self;
        [
            Pos::new(x, y.wrapping_sub(1), z),
            Pos::new(x, y.wrapping_add(1), z),
            Pos::new(x, y, z.wrapping_sub(1)),
            Pos::new(x, y, z.wrapping_add(1)),
            Pos::new(x.wrapping_sub(1), y, z),
            Pos::new(x.wrapping_add(1), y, z),
        ]
    }
}

/// Identifiant d'un appareil, attribué à la pose. Plus petit = plus ancien.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceId(pub u64);

/// Identifiant stable d'un réseau, porté par ses ancrages (spec 1.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NetworkId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    /// Lecteur de bureau : deux supports, sans baie.
    DesktopDrive,
    /// PC de bureau (terminal, jalon 1). Ancre le réseau.
    Pc,
    /// Baie (serveurs, jalon 1). Ancre le réseau avant le PC.
    Rack,
}

impl DeviceKind {
    /// Les longueurs de cuivre se comptent depuis ces appareils (spec 1.2).
    pub const fn is_copper_origin(self) -> bool {
        match self {
            DeviceKind::DesktopDrive | DeviceKind::Pc | DeviceKind::Rack => true,
        }
    }

    /// Rang d'ancrage : l'appareil porte l'identifiant du réseau. Le plus petit rang l'emporte.
    pub const fn anchor_rank(self) -> Option<u8> {
        match self {
            DeviceKind::Rack => Some(0),
            DeviceKind::Pc => Some(1),
            DeviceKind::DesktopDrive => None,
        }
    }

    /// Ordre de mise en pause quand l'énergie manque (spec 2) : 0 s'arrête en premier (ports),
    /// 3 en dernier (le reste).
    pub const fn pause_order(self) -> u8 {
        match self {
            DeviceKind::DesktopDrive | DeviceKind::Pc | DeviceKind::Rack => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CableKind {
    Copper(Tier),
}

impl CableKind {
    /// Bande passante du câble en Mo/s.
    pub fn bandwidth(self, balance: &Balance) -> u64 {
        match self {
            CableKind::Copper(tier) => balance.copper(tier).bandwidth,
        }
    }

    /// Longueur max depuis l'origine la plus proche ; `None` = illimitée (la fibre, plus tard).
    pub fn max_length(self, balance: &Balance) -> Option<u32> {
        match self {
            CableKind::Copper(tier) => Some(balance.copper(tier).max_length),
        }
    }
}

/// Un appareil tel que le calcul de topologie le voit.
#[derive(Clone, Copy, Debug)]
pub struct DeviceView {
    pub pos: Pos,
    pub kind: DeviceKind,
    /// L'identifiant que porte cet appareil s'il est un ancrage.
    pub network_id: Option<NetworkId>,
}

/// Un réseau : ses appareils et ses câbles qui transmettent, triés.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    /// `None` tant que le réseau n'a ni baie ni PC.
    pub id: Option<NetworkId>,
    pub devices: Vec<DeviceId>,
    pub cables: Vec<Pos>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Node {
    Cable,
    Device(DeviceId),
}

#[derive(Clone, Debug, Default)]
pub struct Topology {
    networks: Vec<Network>,
    device_network: HashMap<DeviceId, usize>,
    distance: HashMap<Pos, u32>,
    nodes: HashMap<Pos, Node>,
}

impl Topology {
    /// Calcule les réseaux. `next_id` fournit les nouveaux identifiants de réseau.
    pub fn compute(
        cables: &HashMap<Pos, CableKind>,
        devices: &BTreeMap<DeviceId, DeviceView>,
        balance: &Balance,
        next_id: &mut u64,
    ) -> Topology {
        let distance = copper_distances(cables, devices, balance);
        let mut nodes = HashMap::with_capacity(devices.len() + distance.len());
        for &pos in distance.keys() {
            nodes.insert(pos, Node::Cable);
        }
        for (&id, device) in devices {
            nodes.insert(device.pos, Node::Device(id));
        }

        // Les composantes, dans l'ordre des appareils : chacune contient au moins un appareil,
        // puisqu'un câble ne transmet que s'il est à portée d'une origine.
        let mut parts: Vec<(Vec<DeviceId>, Vec<Pos>)> = Vec::new();
        let mut seen = HashSet::new();
        for device in devices.values() {
            if !seen.insert(device.pos) {
                continue;
            }
            let (mut members, mut links) = (Vec::new(), Vec::new());
            let mut queue = VecDeque::from([device.pos]);
            while let Some(pos) = queue.pop_front() {
                match nodes[&pos] {
                    Node::Device(id) => members.push(id),
                    Node::Cable => links.push(pos),
                }
                for next in pos.neighbors() {
                    if nodes.contains_key(&next) && seen.insert(next) {
                        queue.push_back(next);
                    }
                }
            }
            members.sort_unstable();
            links.sort_unstable();
            parts.push((members, links));
        }

        let ids = network_ids(&parts, devices, next_id);
        let mut device_network = HashMap::with_capacity(devices.len());
        let networks = parts
            .into_iter()
            .zip(ids)
            .enumerate()
            .map(|(index, ((members, links), id))| {
                for &member in &members {
                    device_network.insert(member, index);
                }
                Network { id, devices: members, cables: links }
            })
            .collect();
        Topology { networks, device_network, distance, nodes }
    }

    pub fn networks(&self) -> &[Network] {
        &self.networks
    }

    /// L'indice dans [`networks`](Self::networks) du réseau de cet appareil.
    pub fn network_index(&self, device: DeviceId) -> Option<usize> {
        self.device_network.get(&device).copied()
    }

    pub fn network_of(&self, device: DeviceId) -> Option<&Network> {
        self.network_index(device).map(|index| &self.networks[index])
    }

    /// Longueur de cuivre d'un câble depuis l'origine la plus proche, ou `None` s'il ne
    /// transmet pas (hors de portée : voyant rouge) ou si ce n'est pas un câble.
    pub fn copper_distance(&self, pos: Pos) -> Option<u32> {
        self.distance.get(&pos).copied()
    }

    /// Les câbles traversés par le plus court chemin entre deux appareils. `Some(vec![])`
    /// quand c'est le même appareil ou qu'ils se touchent ; `None` sans chemin.
    pub fn path(&self, from: Pos, to: Pos) -> Option<Vec<Pos>> {
        if from == to {
            return Some(Vec::new());
        }
        if !self.nodes.contains_key(&from) || !self.nodes.contains_key(&to) {
            return None;
        }
        let mut parent = HashMap::from([(from, from)]);
        let mut queue = VecDeque::from([from]);
        while let Some(pos) = queue.pop_front() {
            if pos == to {
                break;
            }
            for next in pos.neighbors() {
                if self.nodes.contains_key(&next) && !parent.contains_key(&next) {
                    parent.insert(next, pos);
                    queue.push_back(next);
                }
            }
        }
        let mut step = *parent.get(&to)?;
        let mut links = Vec::new();
        while step != from {
            if self.nodes[&step] == Node::Cable {
                links.push(step);
            }
            step = parent[&step];
        }
        links.reverse();
        Some(links)
    }
}

/// Plus court chemin en blocs de câble depuis l'origine la plus proche (parcours en largeur
/// depuis toutes les origines à la fois). Un câble au-delà de sa longueur max n'est pas atteint
/// et n'en atteint pas d'autres. Seuls les câbles se comptent : un appareil qui n'est pas une
/// origine ne relaie pas la longueur.
fn copper_distances(
    cables: &HashMap<Pos, CableKind>,
    devices: &BTreeMap<DeviceId, DeviceView>,
    balance: &Balance,
) -> HashMap<Pos, u32> {
    let reachable = |pos: Pos, length: u32| {
        cables
            .get(&pos)
            .is_some_and(|cable| cable.max_length(balance).is_none_or(|max| length <= max))
    };
    let mut distance = HashMap::new();
    let mut queue = VecDeque::new();
    for device in devices.values().filter(|device| device.kind.is_copper_origin()) {
        for next in device.pos.neighbors() {
            if !distance.contains_key(&next) && reachable(next, 1) {
                distance.insert(next, 1);
                queue.push_back(next);
            }
        }
    }
    while let Some(pos) = queue.pop_front() {
        let length = distance[&pos] + 1;
        for next in pos.neighbors() {
            if !distance.contains_key(&next) && reachable(next, length) {
                distance.insert(next, length);
                queue.push_back(next);
            }
        }
    }
    distance
}

/// Identifiants des morceaux (spec 1.1). Chaque morceau revendique l'identifiant de son meilleur
/// ancrage qui en porte un (baie avant PC, puis le plus ancien). Si plusieurs morceaux
/// revendiquent le même (une scission), celui dont l'ancrage est prioritaire le garde ; les
/// autres morceaux ancrés en reçoivent un nouveau ; un morceau sans ancrage n'en a pas.
fn network_ids(
    parts: &[(Vec<DeviceId>, Vec<Pos>)],
    devices: &BTreeMap<DeviceId, DeviceView>,
    next_id: &mut u64,
) -> Vec<Option<NetworkId>> {
    let claims: Vec<Option<((u8, DeviceId), NetworkId)>> = parts
        .iter()
        .map(|(members, _)| {
            members
                .iter()
                .filter_map(|&member| {
                    let device = &devices[&member];
                    Some(((device.kind.anchor_rank()?, member), device.network_id?))
                })
                .min_by_key(|&(priority, _)| priority)
        })
        .collect();
    let mut winners: HashMap<NetworkId, (u8, DeviceId)> = HashMap::new();
    for &(priority, id) in claims.iter().flatten() {
        winners.entry(id).and_modify(|best| *best = (*best).min(priority)).or_insert(priority);
    }
    parts
        .iter()
        .zip(&claims)
        .map(|((members, _), claim)| {
            if !members.iter().any(|member| devices[member].kind.anchor_rank().is_some()) {
                return None;
            }
            match *claim {
                Some((priority, id)) if winners[&id] == priority => Some(id),
                _ => {
                    let id = NetworkId(*next_id);
                    *next_id += 1;
                    Some(id)
                }
            }
        })
        .collect()
}
