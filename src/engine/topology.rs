//! Formation du réseau : composantes connexes, longueur de cuivre, identifiants et arbre de
//! routage (spec 1.1, 1.2, 1.4).
//!
//! Le calcul part d'une vue figée des câbles et des appareils et ne touche à rien d'autre : il
//! peut tourner sur un worker (conception, « Topologie »).

use std::collections::{HashMap, HashSet, VecDeque};

use crate::balance::{Balance, KO_PER_MO, Tier};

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
    /// Baie : 4 emplacements de serveur. Ancre le réseau avant le PC.
    Rack,
    /// Grande baie : 8 emplacements de serveur.
    LargeRack,
    /// Onduleur créatif : une réserve sans fond, pour les tests. Ne consomme rien, ne déplace
    /// rien, n'allonge pas la portée du cuivre.
    CreativeUps,
    /// Port d'entrée : aspire l'inventaire qu'il regarde vers le réseau (spec 9.1).
    ImportPort(Tier),
    /// Port de sortie : pousse des objets choisis vers l'inventaire qu'il regarde.
    ExportPort(Tier),
}

impl DeviceKind {
    /// Un port : d'entrée ou de sortie.
    pub const fn is_port(self) -> bool {
        matches!(self, DeviceKind::ImportPort(_) | DeviceKind::ExportPort(_))
    }

    /// Les longueurs de cuivre se comptent depuis ces appareils (spec 1.2).
    pub const fn is_copper_origin(self) -> bool {
        match self {
            DeviceKind::DesktopDrive | DeviceKind::Pc | DeviceKind::Rack | DeviceKind::LargeRack => true,
            DeviceKind::CreativeUps | DeviceKind::ImportPort(_) | DeviceKind::ExportPort(_) => false,
        }
    }

    /// Rang d'ancrage : l'appareil porte l'identifiant du réseau. Le plus petit rang l'emporte.
    pub const fn anchor_rank(self) -> Option<u8> {
        match self {
            DeviceKind::Rack | DeviceKind::LargeRack => Some(0),
            DeviceKind::Pc => Some(1),
            DeviceKind::DesktopDrive | DeviceKind::CreativeUps | DeviceKind::ImportPort(_) | DeviceKind::ExportPort(_) => None,
        }
    }

    /// Ordre de mise en pause quand l'énergie manque (spec 2) : 0 s'arrête en premier (ports),
    /// 3 en dernier (le reste).
    pub const fn pause_order(self) -> u8 {
        match self {
            DeviceKind::DesktopDrive
            | DeviceKind::Pc
            | DeviceKind::Rack
            | DeviceKind::LargeRack
            | DeviceKind::CreativeUps => 3,
            DeviceKind::ImportPort(_) | DeviceKind::ExportPort(_) => 0,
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

/// Indice dense d'un nœud (câble qui transmet ou appareil) dans une topologie.
pub type Node = u32;

const NO_PARENT: Node = Node::MAX;

/// Un nœud de l'arbre d'un réseau. L'arbre part du plus ancien appareil du réseau et suit un
/// parcours en largeur dans l'ordre fixe des voisins : il est déterministe.
#[derive(Clone, Copy, Debug)]
struct TreeNode {
    pos: Pos,
    parent: Node,
    depth: u32,
    /// Bande passante en Ko/s si c'est un câble, `None` si c'est un appareil.
    capacity: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct Topology {
    networks: Vec<Network>,
    /// Pour chaque appareil : son réseau et son rang dans `Network::devices`.
    device_network: HashMap<DeviceId, (usize, usize)>,
    device_node: HashMap<DeviceId, Node>,
    distance: HashMap<Pos, u32>,
    out_of_range: Vec<Pos>,
    tree: Vec<TreeNode>,
}

impl Topology {
    /// Calcule les réseaux. `devices` est trié par identifiant ; `next_id` fournit les nouveaux
    /// identifiants de réseau.
    pub fn compute(
        cables: &HashMap<Pos, CableKind>,
        devices: &[(DeviceId, DeviceView)],
        balance: &Balance,
        next_id: &mut u64,
    ) -> Topology {
        let distance = copper_distances(cables, devices, balance);
        let out_of_range = out_of_range(cables, &distance);
        let occupied: HashMap<Pos, DeviceId> = devices.iter().map(|&(id, device)| (device.pos, id)).collect();
        let mut index: HashMap<Pos, Node> = HashMap::with_capacity(devices.len() + distance.len());
        let mut tree: Vec<TreeNode> = Vec::with_capacity(devices.len() + distance.len());
        let mut device_node = HashMap::with_capacity(devices.len());

        // Les composantes, dans l'ordre des appareils : chacune part de son plus ancien appareil
        // et contient au moins un appareil, puisqu'un câble ne transmet que s'il est à portée
        // d'une origine. Le parcours en largeur trace en même temps l'arbre du réseau.
        let mut parts: Vec<(Vec<DeviceId>, Vec<Pos>)> = Vec::new();
        for &(root, view) in devices {
            if index.contains_key(&view.pos) {
                continue;
            }
            let (mut members, mut links) = (Vec::new(), Vec::new());
            index.insert(view.pos, tree.len() as Node);
            tree.push(TreeNode { pos: view.pos, parent: NO_PARENT, depth: 0, capacity: None });
            device_node.insert(root, (tree.len() - 1) as Node);
            members.push(root);
            let mut queue = VecDeque::from([(tree.len() - 1) as Node]);
            while let Some(node) = queue.pop_front() {
                let TreeNode { pos, depth, .. } = tree[node as usize];
                for next in pos.neighbors() {
                    if index.contains_key(&next) {
                        continue;
                    }
                    let capacity = if let Some(&id) = occupied.get(&next) {
                        device_node.insert(id, tree.len() as Node);
                        members.push(id);
                        None
                    } else if distance.contains_key(&next) {
                        links.push(next);
                        Some(cables[&next].bandwidth(balance) * KO_PER_MO)
                    } else {
                        continue;
                    };
                    index.insert(next, tree.len() as Node);
                    tree.push(TreeNode { pos: next, parent: node, depth: depth + 1, capacity });
                    queue.push_back((tree.len() - 1) as Node);
                }
            }
            members.sort_unstable();
            links.sort_unstable();
            parts.push((members, links));
        }

        let views: HashMap<DeviceId, DeviceView> = devices.iter().copied().collect();
        let ids = network_ids(&parts, &views, next_id);
        let mut device_network = HashMap::with_capacity(devices.len());
        let networks = parts
            .into_iter()
            .zip(ids)
            .enumerate()
            .map(|(index, ((members, links), id))| {
                for (rank, &member) in members.iter().enumerate() {
                    device_network.insert(member, (index, rank));
                }
                Network { id, devices: members, cables: links }
            })
            .collect();
        Topology { networks, device_network, device_node, distance, out_of_range, tree }
    }

    pub fn networks(&self) -> &[Network] {
        &self.networks
    }

    /// L'indice dans [`networks`](Self::networks) du réseau de cet appareil.
    pub fn network_index(&self, device: DeviceId) -> Option<usize> {
        self.device_network.get(&device).map(|&(network, _)| network)
    }

    /// Le réseau de cet appareil et son rang dans la liste des appareils de ce réseau.
    pub(crate) fn place_of(&self, device: DeviceId) -> Option<(usize, usize)> {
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

    /// Les câbles au voyant rouge, triés : au-delà de leur longueur max, mais reliés par d'autres
    /// câbles à un câble qui transmet (spec 1.2). Un câble relié à aucune origine n'y est pas :
    /// il ne dépasse rien, il n'est relié à rien.
    pub fn out_of_range(&self) -> &[Pos] {
        &self.out_of_range
    }

    /// Les câbles qu'emprunte le trafic entre deux appareils : le chemin qui les relie dans
    /// l'arbre du réseau (spec 1.4). `Some(vec![])` quand c'est le même appareil ou qu'ils se
    /// touchent ; `None` s'ils ne sont pas dans le même réseau.
    pub fn route(&self, from: DeviceId, to: DeviceId) -> Option<Vec<Node>> {
        if self.network_index(from)? != self.network_index(to)? {
            return None;
        }
        let (mut a, mut b) = (self.device_node[&from], self.device_node[&to]);
        let (pos_a, pos_b) = (self.tree[a as usize].pos, self.tree[b as usize].pos);
        if a == b || pos_a.neighbors().contains(&pos_b) {
            return Some(Vec::new());
        }
        let (mut up, mut down) = (Vec::new(), Vec::new());
        let climb = |node: &mut Node, links: &mut Vec<Node>| {
            let entry = self.tree[*node as usize];
            if entry.capacity.is_some() {
                links.push(*node);
            }
            *node = entry.parent;
        };
        while self.tree[a as usize].depth > self.tree[b as usize].depth {
            climb(&mut a, &mut up);
        }
        while self.tree[b as usize].depth > self.tree[a as usize].depth {
            climb(&mut b, &mut down);
        }
        while a != b {
            climb(&mut a, &mut up);
            climb(&mut b, &mut down);
        }
        if self.tree[a as usize].capacity.is_some() {
            up.push(a);
        }
        up.extend(down.into_iter().rev());
        Some(up)
    }

    /// Comme [`route`](Self::route), en positions de blocs.
    pub fn path(&self, from: DeviceId, to: DeviceId) -> Option<Vec<Pos>> {
        Some(self.route(from, to)?.into_iter().map(|node| self.tree[node as usize].pos).collect())
    }

    /// Bande passante d'un câble de l'arbre, en Ko/s (0 pour un appareil).
    pub fn capacity(&self, node: Node) -> u64 {
        self.tree[node as usize].capacity.unwrap_or(0)
    }

    /// Nombre de nœuds (câbles qui transmettent et appareils).
    pub fn node_count(&self) -> usize {
        self.tree.len()
    }
}

/// Plus court chemin en blocs de câble depuis l'origine la plus proche (parcours en largeur
/// depuis toutes les origines à la fois). Un câble au-delà de sa longueur max n'est pas atteint
/// et n'en atteint pas d'autres. Seuls les câbles se comptent : un appareil qui n'est pas une
/// origine ne relaie pas la longueur.
fn copper_distances(
    cables: &HashMap<Pos, CableKind>,
    devices: &[(DeviceId, DeviceView)],
    balance: &Balance,
) -> HashMap<Pos, u32> {
    let reachable = |pos: Pos, length: u32| {
        cables
            .get(&pos)
            .is_some_and(|cable| cable.max_length(balance).is_none_or(|max| length <= max))
    };
    let mut distance = HashMap::new();
    let mut queue = VecDeque::new();
    for (_, device) in devices.iter().filter(|(_, device)| device.kind.is_copper_origin()) {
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

/// Les câbles qui ne transmettent pas mais touchent, de câble en câble, un câble qui transmet.
fn out_of_range(cables: &HashMap<Pos, CableKind>, distance: &HashMap<Pos, u32>) -> Vec<Pos> {
    let beyond = |pos: &Pos| cables.contains_key(pos) && !distance.contains_key(pos);
    let mut red: HashSet<Pos> = HashSet::new();
    let mut queue: VecDeque<Pos> = VecDeque::new();
    for pos in distance.keys() {
        for next in pos.neighbors() {
            if beyond(&next) && red.insert(next) {
                queue.push_back(next);
            }
        }
    }
    while let Some(pos) = queue.pop_front() {
        for next in pos.neighbors() {
            if beyond(&next) && red.insert(next) {
                queue.push_back(next);
            }
        }
    }
    let mut red: Vec<Pos> = red.into_iter().collect();
    red.sort_unstable();
    red
}

/// Identifiants des morceaux (spec 1.1). Chaque morceau revendique l'identifiant de son meilleur
/// ancrage qui en porte un (baie avant PC, puis le plus ancien). Si plusieurs morceaux
/// revendiquent le même (une scission), celui dont l'ancrage est prioritaire le garde ; les
/// autres morceaux ancrés en reçoivent un nouveau ; un morceau sans ancrage n'en a pas.
fn network_ids(
    parts: &[(Vec<DeviceId>, Vec<Pos>)],
    devices: &HashMap<DeviceId, DeviceView>,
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
