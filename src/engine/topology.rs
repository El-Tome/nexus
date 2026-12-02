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
    /// Switch 8, 24 ou 48 ports (niveaux 1 à 3) : entrée en fibre ou en cuivre, sortie en
    /// faisceau (spec 1.3).
    Switch(Tier),
    /// Fabricateur (spec 7.5) : exécute les recettes d'établi des commandes, sans machine
    /// externe ; ses emplacements gardent des clés USB, qui font connaître leurs programmes au
    /// réseau.
    Fabricator(Tier),
    /// Automate (spec 7.5) : posé contre la machine d'un autre mod, il y pousse les ingrédients
    /// des programmes de traitement de ses clés et en reprend les résultats.
    Automate,
    /// Planificateur (spec 9.2) : des règles « quand … alors … ».
    Scheduler,
    /// Onduleur, niveau 1 ou 2 (spec 2) : une grande réserve d'énergie, posée sur le réseau.
    Ups(Tier),
    /// Échangeur (spec 3.3) : collé à une baie, il la refroidit avec ses modules.
    Exchanger,
    /// Borne Wi-Fi, niveau 1 à 3 (spec 10) : le smartphone travaille à sa portée.
    AccessPoint(Tier),
    /// Antenne satellite (spec 11.1) : relie le réseau à un autre, dans une autre dimension.
    Satellite,
    /// Chargeur de smartphone (spec 10) : il prend sur la réserve du réseau.
    Charger,
}

impl DeviceKind {
    /// Un port : d'entrée ou de sortie.
    pub const fn is_port(self) -> bool {
        matches!(self, DeviceKind::ImportPort(_) | DeviceKind::ExportPort(_))
    }

    /// Les longueurs de cuivre se comptent depuis ces appareils (spec 1.2).
    pub const fn is_copper_origin(self) -> bool {
        match self {
            DeviceKind::DesktopDrive | DeviceKind::Pc | DeviceKind::Rack | DeviceKind::LargeRack | DeviceKind::Switch(_) => {
                true
            }
            DeviceKind::CreativeUps
            | DeviceKind::ImportPort(_)
            | DeviceKind::ExportPort(_)
            | DeviceKind::Fabricator(_)
            | DeviceKind::Automate
            | DeviceKind::Scheduler
            | DeviceKind::Ups(_)
            | DeviceKind::Exchanger
            | DeviceKind::AccessPoint(_)
            | DeviceKind::Satellite
            | DeviceKind::Charger => false,
        }
    }

    /// Rang d'ancrage : l'appareil porte l'identifiant du réseau. Le plus petit rang l'emporte.
    pub const fn anchor_rank(self) -> Option<u8> {
        match self {
            DeviceKind::Rack | DeviceKind::LargeRack => Some(0),
            DeviceKind::Pc => Some(1),
            DeviceKind::DesktopDrive
            | DeviceKind::CreativeUps
            | DeviceKind::ImportPort(_)
            | DeviceKind::ExportPort(_)
            | DeviceKind::Switch(_)
            | DeviceKind::Fabricator(_)
            | DeviceKind::Automate
            | DeviceKind::Scheduler
            | DeviceKind::Ups(_)
            | DeviceKind::Exchanger
            | DeviceKind::AccessPoint(_)
            | DeviceKind::Satellite
            | DeviceKind::Charger => None,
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
            | DeviceKind::CreativeUps
            | DeviceKind::Switch(_)
            | DeviceKind::Scheduler
            | DeviceKind::Ups(_)
            | DeviceKind::Exchanger => 3,
            // Le Wi-Fi s'arrête avant le stockage : sans lui, on revient au PC.
            DeviceKind::AccessPoint(_) | DeviceKind::Satellite => 2,
            DeviceKind::Charger => 1,
            DeviceKind::ImportPort(_) | DeviceKind::ExportPort(_) => 0,
            DeviceKind::Fabricator(_) | DeviceKind::Automate => 1,
        }
    }
}

/// Un côté de bloc : celui vers lequel un port regarde, ou d'où vient un faisceau.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum Side {
    #[default]
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Side {
    pub const ALL: [Side; 6] = [Side::Down, Side::Up, Side::North, Side::South, Side::West, Side::East];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn opposite(self) -> Side {
        match self {
            Side::Down => Side::Up,
            Side::Up => Side::Down,
            Side::North => Side::South,
            Side::South => Side::North,
            Side::West => Side::East,
            Side::East => Side::West,
        }
    }

    /// Le bloc voisin de `pos` de ce côté.
    pub const fn of(self, pos: Pos) -> Pos {
        let [dx, dy, dz] = match self {
            Side::Down => [0, -1, 0],
            Side::Up => [0, 1, 0],
            Side::North => [0, 0, -1],
            Side::South => [0, 0, 1],
            Side::West => [-1, 0, 0],
            Side::East => [1, 0, 0],
        };
        Pos::new(pos.x + dx, pos.y + dy, pos.z + dz)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CableKind {
    Copper(Tier),
    /// Fibre niveau 1 ou 2 : sans longueur max ; seuls les switchs, les baies et l'antenne
    /// satellite s'y branchent.
    Fiber(Tier),
    /// Un bloc de faisceau, et le côté de son bloc précédent (le switch, ou le faisceau d'avant).
    Bundle(Side),
}

impl CableKind {
    /// Bande passante du câble en Mo/s ; `None` pour un faisceau, dont chaque brin est un lien
    /// dédié.
    pub fn bandwidth(self, balance: &Balance) -> Option<u64> {
        match self {
            CableKind::Copper(tier) => Some(balance.copper(tier).bandwidth),
            CableKind::Fiber(tier) => Some(balance.fiber(tier)),
            CableKind::Bundle(_) => None,
        }
    }

    /// Longueur max depuis l'origine la plus proche pour le cuivre, depuis son switch pour un
    /// faisceau ; `None` = illimitée (la fibre).
    pub fn max_length(self, balance: &Balance) -> Option<u32> {
        match self {
            CableKind::Copper(tier) => Some(balance.copper(tier).max_length),
            CableKind::Fiber(_) => None,
            CableKind::Bundle(_) => Some(balance.bundle_max_length),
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
    /// Bande passante en Ko/s d'un câble cuivre, d'une fibre ou d'un switch ; `None` pour un
    /// appareil ou un faisceau, qui ne limitent rien.
    capacity: Option<u64>,
}

/// Un bloc de faisceau, pour son affichage : où il continue, et les brins qui y entrent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BundleView {
    /// Le côté du bloc suivant, s'il y en a un.
    pub next: Option<Side>,
    /// Brins encore libres en entrant dans ce bloc, sur `total` ; `total` vaut 0 pour un bloc
    /// qu'aucun switch ne relie.
    pub free: u32,
    pub total: u32,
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
    bundles: HashMap<Pos, BundleView>,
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
        let occupied: HashMap<Pos, (DeviceId, DeviceKind)> =
            devices.iter().map(|&(id, device)| (device.pos, (id, device.kind))).collect();
        let distance = copper_distances(cables, devices, balance);
        let fiber = fiber_reach(cables, devices);
        let lines = Lines::trace(cables, devices, &occupied, balance);
        let mut out_of_range = out_of_range(cables, &distance);
        out_of_range.extend(lines.red.iter().copied());
        out_of_range.sort_unstable();
        out_of_range.dedup();
        // Ce qu'est un bloc pour le réseau : un appareil, ou un câble qui transmet.
        let element = |pos: Pos| -> Option<Element> {
            if let Some(&(_, kind)) = occupied.get(&pos) {
                return Some(Element::Device(kind));
            }
            let cable = *cables.get(&pos)?;
            let transmits = match cable {
                CableKind::Copper(_) => distance.contains_key(&pos),
                CableKind::Fiber(_) => fiber.contains(&pos),
                CableKind::Bundle(_) => lines.blocks.contains_key(&pos),
            };
            transmits.then_some(Element::Cable(cable))
        };
        let mut index: HashMap<Pos, Node> = HashMap::with_capacity(devices.len() + distance.len());
        let mut tree: Vec<TreeNode> = Vec::with_capacity(devices.len() + distance.len());
        let mut device_node = HashMap::with_capacity(devices.len());

        // Les composantes, dans l'ordre des appareils : chacune part de son plus ancien appareil
        // et contient au moins un appareil, puisqu'un câble ne transmet que s'il est relié à une
        // origine. Le parcours en largeur trace en même temps l'arbre du réseau.
        let mut parts: Vec<(Vec<DeviceId>, Vec<Pos>)> = Vec::new();
        for &(root, view) in devices {
            if index.contains_key(&view.pos) {
                continue;
            }
            let (mut members, mut links) = (Vec::new(), Vec::new());
            index.insert(view.pos, tree.len() as Node);
            tree.push(TreeNode { pos: view.pos, parent: NO_PARENT, depth: 0, capacity: capacity(Element::Device(view.kind), balance) });
            device_node.insert(root, (tree.len() - 1) as Node);
            members.push(root);
            let mut queue = VecDeque::from([(tree.len() - 1) as Node]);
            while let Some(node) = queue.pop_front() {
                let TreeNode { pos, depth, .. } = tree[node as usize];
                let here = element(pos).expect("un nœud de l'arbre est un appareil ou un câble qui transmet");
                for next in pos.neighbors() {
                    if index.contains_key(&next) {
                        continue;
                    }
                    let Some(there) = element(next) else { continue };
                    if !lines.connects((pos, here), (next, there)) {
                        continue;
                    }
                    match there {
                        Element::Device(_) => {
                            let (id, _) = occupied[&next];
                            device_node.insert(id, tree.len() as Node);
                            members.push(id);
                        }
                        Element::Cable(_) => links.push(next),
                    }
                    index.insert(next, tree.len() as Node);
                    tree.push(TreeNode { pos: next, parent: node, depth: depth + 1, capacity: capacity(there, balance) });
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
        Topology { networks, device_network, device_node, distance, out_of_range, tree, bundles: lines.views }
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

    /// L'état d'un bloc de faisceau, pour son affichage.
    pub fn bundle(&self, pos: Pos) -> Option<BundleView> {
        self.bundles.get(&pos).copied()
    }

    /// Tous les blocs de faisceau, reliés ou non.
    pub fn bundles(&self) -> impl Iterator<Item = (Pos, BundleView)> + '_ {
        self.bundles.iter().map(|(&pos, &view)| (pos, view))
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
    let reachable = |pos: Pos, length: u32| match cables.get(&pos) {
        Some(&cable @ CableKind::Copper(_)) => cable.max_length(balance).is_none_or(|max| length <= max),
        _ => false,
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

/// Les câbles cuivre qui ne transmettent pas mais touchent, de câble en câble, un câble cuivre
/// qui transmet.
fn out_of_range(cables: &HashMap<Pos, CableKind>, distance: &HashMap<Pos, u32>) -> Vec<Pos> {
    let beyond = |pos: &Pos| matches!(cables.get(pos), Some(CableKind::Copper(_))) && !distance.contains_key(pos);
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

/// Un bloc vu par le calcul des réseaux.
#[derive(Clone, Copy, Debug)]
enum Element {
    Device(DeviceKind),
    /// Un câble qui transmet.
    Cable(CableKind),
}

/// Ce qu'un élément offre au trafic, en Ko/s : un câble cuivre ou une fibre, sa bande passante ;
/// un switch, sa bande passante interne. Un faisceau et les autres appareils ne limitent rien.
fn capacity(element: Element, balance: &Balance) -> Option<u64> {
    match element {
        Element::Device(DeviceKind::Switch(tier)) => Some(balance.switch(tier).bandwidth * KO_PER_MO),
        Element::Device(_) => None,
        Element::Cable(cable) => cable.bandwidth(balance).map(|bandwidth| bandwidth * KO_PER_MO),
    }
}

/// Les fibres qui transmettent : reliées, de fibre en fibre, à un switch ou à une baie. La fibre
/// n'a pas de longueur max (spec 1.2).
fn fiber_reach(cables: &HashMap<Pos, CableKind>, devices: &[(DeviceId, DeviceView)]) -> HashSet<Pos> {
    let is_fiber = |pos: &Pos| matches!(cables.get(pos), Some(CableKind::Fiber(_)));
    let mut reached = HashSet::new();
    let mut queue = VecDeque::new();
    for (_, device) in devices.iter().filter(|(_, device)| takes_fiber(device.kind)) {
        for next in device.pos.neighbors() {
            if is_fiber(&next) && reached.insert(next) {
                queue.push_back(next);
            }
        }
    }
    while let Some(pos) = queue.pop_front() {
        for next in pos.neighbors() {
            if is_fiber(&next) && reached.insert(next) {
                queue.push_back(next);
            }
        }
    }
    reached
}

/// Seuls les switchs, les baies et l'antenne satellite se branchent sur une fibre (spec 1.2).
fn takes_fiber(kind: DeviceKind) -> bool {
    matches!(kind, DeviceKind::Switch(_) | DeviceKind::Rack | DeviceKind::LargeRack | DeviceKind::Satellite)
}

/// Un bloc d'une ligne de faisceau qui transmet.
#[derive(Clone, Copy, Debug)]
struct LineBlock {
    /// Le bloc d'avant : le switch pour le premier, sinon le faisceau précédent.
    prev: Pos,
    next: Option<Pos>,
}

/// Les lignes de faisceau, suivies depuis leur switch (spec 1.3).
#[derive(Default)]
struct Lines {
    blocks: HashMap<Pos, LineBlock>,
    /// (bloc de faisceau, appareil) : l'appareil tient un brin à ce bloc.
    strands: HashSet<(Pos, Pos)>,
    /// Au-delà de la longueur max, ou sur une ramification.
    red: Vec<Pos>,
    views: HashMap<Pos, BundleView>,
}

impl Lines {
    /// Chaque switch, dans l'ordre des appareils, donne ses brins le long de ses lignes : les
    /// lignes partent de ses faces dans l'ordre fixe des côtés, et dans une ligne, les appareils
    /// collés prennent un brin du switch vers le bout, un par appareil. Un switch collé au faisceau
    /// n'en prend pas : il entre par la fibre ou le cuivre. Une ligne suit le bloc dont le côté
    /// d'origine pointe vers elle ; s'il y en a plusieurs (une ramification), le premier dans
    /// l'ordre des côtés continue, les autres restent en rouge avec ce qui les suit.
    fn trace(
        cables: &HashMap<Pos, CableKind>,
        devices: &[(DeviceId, DeviceView)],
        occupied: &HashMap<Pos, (DeviceId, DeviceKind)>,
        balance: &Balance,
    ) -> Lines {
        let successors = |pos: Pos| -> Vec<Pos> {
            Side::ALL
                .into_iter()
                .map(|side| side.of(pos))
                .filter(|next| matches!(cables.get(next), Some(CableKind::Bundle(from)) if from.of(*next) == pos))
                .collect()
        };
        let mut lines = Lines::default();
        let mut red: HashSet<Pos> = HashSet::new();
        let paint = |start: Pos, red: &mut HashSet<Pos>| {
            let mut queue = VecDeque::from([start]);
            while let Some(pos) = queue.pop_front() {
                if red.insert(pos) {
                    queue.extend(successors(pos));
                }
            }
        };
        let mut free_at: HashMap<Pos, (u32, u32)> = HashMap::new();
        for (_, switch) in devices {
            let DeviceKind::Switch(tier) = switch.kind else { continue };
            let total = balance.switch(tier).ports;
            let mut free = total;
            let mut holders: HashSet<Pos> = HashSet::new();
            for start in successors(switch.pos) {
                let (mut current, mut prev, mut length) = (Some(start), switch.pos, 1);
                while let Some(pos) = current {
                    if lines.blocks.contains_key(&pos) || red.contains(&pos) {
                        break;
                    }
                    if length > balance.bundle_max_length {
                        paint(pos, &mut red);
                        break;
                    }
                    free_at.insert(pos, (free, total));
                    for neighbor in pos.neighbors() {
                        let Some(&(_, kind)) = occupied.get(&neighbor) else { continue };
                        if !matches!(kind, DeviceKind::Switch(_)) && free > 0 && holders.insert(neighbor) {
                            free -= 1;
                            lines.strands.insert((pos, neighbor));
                        }
                    }
                    let mut next = successors(pos).into_iter();
                    let chosen = next.next();
                    for branch in next {
                        paint(branch, &mut red);
                    }
                    lines.blocks.insert(pos, LineBlock { prev, next: chosen });
                    (prev, current, length) = (pos, chosen, length + 1);
                }
            }
        }
        for (&pos, &cable) in cables {
            if let CableKind::Bundle(_) = cable {
                let next = Side::ALL.into_iter().find(|side| successors(pos).contains(&side.of(pos)));
                let (free, total) = free_at.get(&pos).copied().unwrap_or((0, 0));
                lines.views.insert(pos, BundleView { next, free, total });
            }
        }
        lines.red = red.into_iter().collect();
        lines
    }

    /// Deux éléments voisins se branchent-ils l'un sur l'autre ?
    fn connects(&self, (a, here): (Pos, Element), (b, there): (Pos, Element)) -> bool {
        match (here, there) {
            (Element::Device(_), Element::Device(_)) => true,
            (Element::Cable(first), Element::Cable(second)) => match (first, second) {
                (CableKind::Copper(_), CableKind::Copper(_)) | (CableKind::Fiber(_), CableKind::Fiber(_)) => true,
                (CableKind::Bundle(_), CableKind::Bundle(_)) => {
                    self.blocks[&a].next == Some(b) || self.blocks[&b].next == Some(a)
                }
                _ => false,
            },
            (Element::Cable(cable), Element::Device(kind)) => self.cable_takes(cable, a, kind, b),
            (Element::Device(kind), Element::Cable(cable)) => self.cable_takes(cable, b, kind, a),
        }
    }

    /// Un câble en `at` se branche-t-il sur l'appareil voisin en `device` ?
    fn cable_takes(&self, cable: CableKind, at: Pos, kind: DeviceKind, device: Pos) -> bool {
        match cable {
            CableKind::Copper(_) => true,
            CableKind::Fiber(_) => takes_fiber(kind),
            // Le premier bloc se branche sur son switch ; les autres, sur les appareils qui y
            // tiennent un brin.
            CableKind::Bundle(_) => self.blocks[&at].prev == device || self.strands.contains(&(at, device)),
        }
    }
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
