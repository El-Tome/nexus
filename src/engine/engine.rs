//! L'état d'un niveau (appareils, câbles, transferts) et le tick qui le fait avancer.
//!
//! Le tick suit la conception : la topologie et le partage de la bande passante se calculent sur
//! une vue figée, puis les déplacements s'appliquent un par un, dans l'ordre des transferts.
//! Chaque déplacement retire et dépose la même quantité dans le même appel : c'est la file de
//! transactions, seul endroit où des objets changent de place.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::balance::{Balance, KO_PER_MO, Machine, TICKS_PER_SECOND};
use crate::flow::{self, FlowRequest};
use crate::medium::Medium;
use crate::resource::ResourceKey;
use crate::topology::{CableKind, DeviceId, DeviceKind, DeviceView, NetworkId, Pos, Topology};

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
    /// L'appareil d'entrée, ou tout appareil qui pourrait servir, est en pause faute d'énergie.
    Unpowered,
}

/// La bande passante d'un transfert au dernier tick, en Ko/s (1 Mo/s = 1 024 Ko/s).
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
    /// Bande passante au dernier tick ; `None` quand le transfert était bloqué.
    pub bandwidth: Option<Bandwidth>,
    credit: u64,
    peer: Option<DeviceId>,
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
    energy: u64,
    network_id: Option<NetworkId>,
    powered: bool,
}

impl Device {
    pub(crate) fn restored(
        kind: DeviceKind,
        pos: Pos,
        priority: i32,
        slots: Vec<Option<Medium>>,
        energy: u64,
        network_id: Option<NetworkId>,
    ) -> Self {
        Device { kind, pos, priority, slots, energy, network_id, powered: false }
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

/// Ce qui reste d'un appareil cassé : la couche de jeu rend ses supports au joueur.
#[derive(Clone, Debug)]
pub struct RemovedDevice {
    pub kind: DeviceKind,
    pub media: Vec<Medium>,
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
}

/// Ce qu'un transfert fera ce tick : quel support, à travers quels câbles.
struct Plan {
    id: TransferId,
    slot: Slot,
    links: Vec<Pos>,
    machine: Machine,
}

/// L'état de Nexus dans un niveau.
#[derive(Clone, Debug)]
pub struct Engine {
    balance: Balance,
    cables: HashMap<Pos, CableKind>,
    devices: BTreeMap<DeviceId, Device>,
    occupied: HashMap<Pos, DeviceId>,
    transfers: BTreeMap<TransferId, Transfer>,
    topology: Topology,
    topology_dirty: bool,
    next_device: u64,
    next_network: u64,
    next_transfer: u64,
    ticks: u64,
}

impl Engine {
    pub fn new(balance: Balance) -> Self {
        Engine {
            balance,
            cables: HashMap::new(),
            devices: BTreeMap::new(),
            occupied: HashMap::new(),
            transfers: BTreeMap::new(),
            topology: Topology::default(),
            topology_dirty: false,
            next_device: 1,
            next_network: 1,
            next_transfer: 1,
            ticks: 0,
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
        Engine {
            cables,
            devices,
            occupied,
            topology_dirty: true,
            next_device,
            next_network,
            ..Engine::new(balance)
        }
    }

    pub(crate) fn counters(&self) -> (u64, u64) {
        (self.next_device, self.next_network)
    }

    pub fn balance(&self) -> &Balance {
        &self.balance
    }

    pub fn ticks(&self) -> u64 {
        self.ticks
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
            energy: 0,
            network_id: None,
            powered: false,
        };
        self.devices.insert(id, device);
        self.occupied.insert(pos, id);
        self.topology_dirty = true;
        Ok(id)
    }

    /// Casse un appareil. Ses supports reviennent avec leur contenu ; les transferts qui
    /// entraient ou sortaient par lui sont annulés.
    pub fn remove_device(&mut self, id: DeviceId) -> Option<RemovedDevice> {
        let device = self.devices.remove(&id)?;
        self.occupied.remove(&device.pos);
        self.topology_dirty = true;
        let ids: Vec<TransferId> =
            self.transfers.iter().filter(|(_, t)| t.device == id).map(|(&tid, _)| tid).collect();
        let cancelled = ids
            .into_iter()
            .filter_map(|tid| self.transfers.remove(&tid).map(|t| (tid, t)))
            .collect();
        Some(RemovedDevice {
            kind: device.kind,
            media: device.slots.into_iter().flatten().collect(),
            cancelled,
        })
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
        self.devices.get_mut(&id).map(|device| device.priority = priority).is_some()
    }

    /// Met un support dans un emplacement libre. Le rend s'il ne peut pas y aller.
    pub fn insert_medium(&mut self, id: DeviceId, index: usize, medium: Medium) -> Result<(), Medium> {
        match self.devices.get_mut(&id).and_then(|device| device.slots.get_mut(index)) {
            Some(slot @ None) => {
                *slot = Some(medium);
                Ok(())
            }
            _ => Err(medium),
        }
    }

    /// Retire un support, avec son contenu.
    pub fn take_medium(&mut self, id: DeviceId, index: usize) -> Option<Medium> {
        self.devices.get_mut(&id)?.slots.get_mut(index)?.take()
    }

    /// L'énergie qu'un autre mod pousse dans un appareil. Renvoie ce qui a été accepté.
    pub fn receive_energy(&mut self, id: DeviceId, amount: u64) -> u64 {
        let capacity = self.balance.energy_buffer;
        let Some(device) = self.devices.get_mut(&id) else {
            return 0;
        };
        let accepted = amount.min(capacity.saturating_sub(device.energy));
        device.energy += accepted;
        accepted
    }

    // --- Lecture --------------------------------------------------------------------------------

    /// Les réseaux, recalculés si le monde a changé.
    pub fn topology(&mut self) -> &Topology {
        self.refresh_topology();
        &self.topology
    }

    /// Le stock du réseau de cet appareil : la somme de ses supports. Toujours lisible, même
    /// sans énergie (spec 2).
    pub fn network_stock(&mut self, id: DeviceId) -> BTreeMap<ResourceKey, u128> {
        self.refresh_topology();
        let mut stock = BTreeMap::new();
        let Some(network) = self.topology.network_of(id) else {
            return stock;
        };
        for member in &network.devices {
            for medium in self.devices[member].slots.iter().flatten() {
                for (key, amount) in medium.contents() {
                    *stock.entry(key).or_insert(0) += amount;
                }
            }
        }
        stock
    }

    /// Réserve d'énergie du réseau de cet appareil, en FE.
    pub fn network_energy(&mut self, id: DeviceId) -> u64 {
        self.refresh_topology();
        self.topology
            .network_of(id)
            .map_or(0, |network| network.devices.iter().map(|member| self.devices[member].energy).sum())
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
        self.transfers.remove(&id)
    }

    pub fn transfer(&self, id: TransferId) -> Option<&Transfer> {
        self.transfers.get(&id)
    }

    pub fn transfers(&self) -> impl Iterator<Item = (TransferId, &Transfer)> {
        self.transfers.iter().map(|(&id, transfer)| (id, transfer))
    }

    fn start(&mut self, direction: Direction, device: DeviceId, external: ExternalId, key: ResourceKey, amount: u128) -> Option<TransferId> {
        let kind = self.devices.get(&device)?.kind;
        if amount == 0 || self.balance.machine(kind).is_none() {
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
            credit: 0,
            peer: None,
        };
        self.transfers.insert(id, transfer);
        Some(id)
    }

    // --- Tick -------------------------------------------------------------------------------------

    /// Un tick serveur : topologie, énergie, choix des supports, partage de la bande passante,
    /// puis déplacements dans l'ordre des transferts.
    pub fn tick(&mut self, externals: &mut dyn Externals) -> TickReport {
        self.ticks += 1;
        self.refresh_topology();
        self.update_power();

        let mut plans = Vec::new();
        let ids: Vec<TransferId> = self.transfers.keys().copied().collect();
        for id in ids {
            let plan = self.plan(id, externals);
            let transfer = self.transfers.get_mut(&id).expect("transfert listé à l'instant");
            match plan {
                Ok(plan) => {
                    transfer.blocked = None;
                    transfer.peer = Some(plan.slot.device);
                    plans.push(plan);
                }
                Err(blocked) => {
                    transfer.blocked = Some(blocked);
                    transfer.bandwidth = None;
                    transfer.peer = None;
                }
            }
        }

        let requests: Vec<FlowRequest> = plans
            .iter()
            .map(|plan| FlowRequest { links: plan.links.clone(), demand: demand(plan.machine) })
            .collect();
        let granted = flow::allocate(&requests, |pos| {
            self.cables.get(&pos).map_or(0, |cable| cable.bandwidth(&self.balance) * KO_PER_MO)
        });

        let mut report = TickReport::default();
        for (plan, granted) in plans.into_iter().zip(granted) {
            let bandwidth = Bandwidth { demand: demand(plan.machine), granted, speed: plan.machine.speed };
            self.transfers.get_mut(&plan.id).expect("transfert planifié").bandwidth = Some(bandwidth);
            let moved = self.apply(&plan, bandwidth, externals);
            if moved > 0 {
                report.moved.push((plan.id, moved));
            }
            if self.transfers[&plan.id].remaining == 0 {
                self.transfers.remove(&plan.id);
                report.finished.push(plan.id);
            }
        }
        report
    }

    fn refresh_topology(&mut self) {
        if !self.topology_dirty {
            return;
        }
        let views: BTreeMap<DeviceId, DeviceView> = self
            .devices
            .iter()
            .map(|(&id, device)| {
                (id, DeviceView { pos: device.pos, kind: device.kind, network_id: device.network_id })
            })
            .collect();
        self.topology = Topology::compute(&self.cables, &views, &self.balance, &mut self.next_network);
        for network in self.topology.networks() {
            for member in &network.devices {
                let device = self.devices.get_mut(member).expect("appareil de la topologie");
                if device.kind.anchor_rank().is_some() {
                    device.network_id = network.id;
                }
            }
        }
        self.topology_dirty = false;
    }

    /// Chaque réseau paie la consommation de ses appareils sur sa réserve commune. Si elle ne
    /// suffit pas, les appareils se mettent en pause par classe, ports d'abord (spec 2). Un
    /// appareil est actif s'il a servi un transfert au tick précédent, ou s'il vient d'en recevoir un.
    fn update_power(&mut self) {
        let mut active = HashSet::new();
        for transfer in self.transfers.values().filter(|t| t.blocked.is_none()) {
            active.insert(transfer.device);
            active.extend(transfer.peer);
        }
        for network in self.topology.networks() {
            let demand = |id: &DeviceId| {
                let device = &self.devices[id];
                let power = self.balance.power(device.kind);
                if active.contains(id) { power.active } else { power.idle }
            };
            let mut reserve: u64 = network.devices.iter().map(|id| self.devices[id].energy).sum();
            let mut orders: Vec<u8> = network.devices.iter().map(|id| self.devices[id].kind.pause_order()).collect();
            orders.sort_unstable_by(|a, b| b.cmp(a));
            orders.dedup();
            // Sert d'abord les classes qui se mettent en pause en dernier.
            let mut cutoff = None;
            for order in orders {
                let need: u64 = network
                    .devices
                    .iter()
                    .filter(|id| self.devices[id].kind.pause_order() == order)
                    .map(demand)
                    .sum();
                if need <= reserve {
                    reserve -= need;
                } else {
                    cutoff = Some(order);
                    break;
                }
            }
            let powered: Vec<(DeviceId, bool)> = network
                .devices
                .iter()
                .map(|&id| (id, cutoff.is_none_or(|cut| self.devices[&id].kind.pause_order() > cut)))
                .collect();
            let mut bill: u64 = powered.iter().filter(|(_, on)| *on).map(|(id, _)| demand(id)).sum();
            for (id, on) in powered {
                let device = self.devices.get_mut(&id).expect("appareil du réseau");
                device.powered = on;
                let paid = device.energy.min(bill);
                device.energy -= paid;
                bill -= paid;
            }
        }
    }

    fn plan(&self, id: TransferId, externals: &mut dyn Externals) -> Result<Plan, Blocked> {
        let transfer = &self.transfers[&id];
        let entry = &self.devices[&transfer.device];
        if !entry.powered {
            return Err(Blocked::Unpowered);
        }
        let machine = self.balance.machine(entry.kind).expect("seule une machine reçoit un transfert");
        let network = self.topology.network_index(transfer.device).ok_or(Blocked::Unpowered)?;
        let slot = match transfer.direction {
            Direction::Import => {
                if externals.available(transfer.external, transfer.key, 1) == 0 {
                    return Err(Blocked::NothingToMove);
                }
                self.import_target(network, transfer.key).ok_or(Blocked::NoRoom)?
            }
            Direction::Export => {
                if externals.space(transfer.external, transfer.key, 1) == 0 {
                    return Err(Blocked::NoRoom);
                }
                self.export_source(network, transfer.key).ok_or(Blocked::NothingToMove)?
            }
        };
        let links = self
            .topology
            .path(entry.pos, self.devices[&slot.device].pos)
            .expect("un support du même réseau est toujours joignable");
        Ok(Plan { id, slot, links, machine })
    }

    /// Où entre un objet (spec 5.2) : priorité la plus haute, puis un support qui contient déjà
    /// l'objet, puis le moins rempli ; à égalité, le premier appareil puis le premier emplacement.
    fn import_target(&self, network: usize, key: ResourceKey) -> Option<Slot> {
        let mut best: Option<(Slot, i32, &Medium)> = None;
        for &id in &self.topology.networks()[network].devices {
            let device = &self.devices[&id];
            if !device.powered {
                continue;
            }
            for (index, medium) in device.slots.iter().enumerate() {
                let Some(medium) = medium else { continue };
                if medium.room_for(&self.balance, key, 1) == 0 {
                    continue;
                }
                let candidate = (Slot { device: id, index }, device.priority, medium);
                if best.as_ref().is_none_or(|current| self.better_target(&candidate, current, key)) {
                    best = Some(candidate);
                }
            }
        }
        best.map(|(slot, _, _)| slot)
    }

    fn better_target(&self, a: &(Slot, i32, &Medium), b: &(Slot, i32, &Medium), key: ResourceKey) -> bool {
        if a.1 != b.1 {
            return a.1 > b.1;
        }
        let (holds_a, holds_b) = (a.2.amount(key) > 0, b.2.amount(key) > 0);
        if holds_a != holds_b {
            return holds_a;
        }
        // a moins rempli que b : used_a / cap_a < used_b / cap_b, sans flottant.
        let (used_a, cap_a) = (a.2.used(), a.2.capacity(&self.balance));
        let (used_b, cap_b) = (b.2.used(), b.2.capacity(&self.balance));
        used_a * cap_b < used_b * cap_a
    }

    /// D'où sort un objet (spec 5.2) : priorité la plus basse ; à égalité, le premier appareil
    /// puis le premier emplacement.
    fn export_source(&self, network: usize, key: ResourceKey) -> Option<Slot> {
        let mut best: Option<(Slot, i32)> = None;
        for &id in &self.topology.networks()[network].devices {
            let device = &self.devices[&id];
            if !device.powered {
                continue;
            }
            for (index, medium) in device.slots.iter().enumerate() {
                if medium.as_ref().is_some_and(|medium| medium.amount(key) > 0)
                    && best.is_none_or(|(_, priority)| device.priority < priority)
                {
                    best = Some((Slot { device: id, index }, device.priority));
                }
            }
        }
        best.map(|(slot, _)| slot)
    }

    /// Le déplacement d'un transfert pour ce tick. Retrait et dépôt portent sur la même quantité.
    ///
    /// En entiers, sans arrondi (spec 1.4) : chaque tick, la machine gagne `granted × speed`
    /// crédits, et un objet en coûte `20 × demand`. À pleine bande passante, elle déplace donc
    /// `speed` objets par seconde ; avec la moitié, la moitié.
    fn apply(&mut self, plan: &Plan, bandwidth: Bandwidth, externals: &mut dyn Externals) -> u128 {
        let balance = &self.balance;
        let transfer = self.transfers.get_mut(&plan.id).expect("transfert planifié");
        let gain = bandwidth.granted * bandwidth.speed;
        let cost = TICKS_PER_SECOND * bandwidth.demand;
        transfer.credit = (transfer.credit + gain).min(gain + cost);
        let allowed = u128::from(transfer.credit / cost);
        let medium = self
            .devices
            .get_mut(&plan.slot.device)
            .and_then(|device| device.slots[plan.slot.index].as_mut())
            .expect("le plan vient de choisir ce support");
        let wanted = allowed.min(transfer.remaining);
        let moved = match transfer.direction {
            Direction::Import => {
                let amount = medium.room_for(balance, transfer.key, wanted);
                let amount = externals.available(transfer.external, transfer.key, amount);
                if amount == 0 {
                    0
                } else {
                    let taken = externals.take(transfer.external, transfer.key, amount).min(amount);
                    let stored = medium.insert(balance, transfer.key, taken);
                    debug_assert_eq!(stored, taken, "la place a été vérifiée juste avant");
                    stored
                }
            }
            Direction::Export => {
                let amount = medium.amount(transfer.key).min(wanted);
                let amount = externals.space(transfer.external, transfer.key, amount);
                if amount == 0 {
                    0
                } else {
                    let extracted = medium.extract(transfer.key, amount);
                    let accepted = externals.put(transfer.external, transfer.key, extracted).min(extracted);
                    // Ce que l'inventaire a refusé au dernier moment retourne là d'où il vient.
                    let back = medium.insert(balance, transfer.key, extracted - accepted);
                    debug_assert_eq!(back, extracted - accepted, "la place vient d'être libérée");
                    accepted
                }
            }
        };
        transfer.credit -= u64::try_from(moved).expect("borné par le crédit") * cost;
        transfer.remaining -= moved;
        transfer.moved += moved;
        moved
    }
}

/// La bande passante d'une machine en Ko/s, jamais nulle.
fn demand(machine: Machine) -> u64 {
    machine.bandwidth.max(1) * KO_PER_MO
}
