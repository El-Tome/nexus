//! Le partage entre amis (spec 11.2) : deux réseaux qui ont chacun un serveur réseau se
//! relient, et chacun garde son propre réseau.
//!
//! Chaque côté choisit ce qu'il partage avec l'autre :
//! - des objets, en lecture seule (l'ami les voit et les prend) ou en lecture et écriture (il
//!   peut aussi y ranger ce que son réseau n'a plus la place de garder), avec un plafond
//!   optionnel : l'ami en voit au plus autant à la fois, et n'en range pas au-delà ;
//! - des machines (fabricateurs, automates) que les commandes de l'ami peuvent utiliser ;
//! - un nombre de cœurs de ses serveurs de calcul, prêtés aux commandes de l'ami.
//!
//! Le partage se coupe à tout moment. Les lots déjà partis sur les machines de l'autre finissent
//! leur travail ; ensuite la commande de l'ami ne trouve plus ces machines ni ces cœurs et
//! attend, sans rien perdre. Un journal garde ce que chacun a pris, rangé ou fabriqué chez
//! l'autre.
//!
//! Un lien vaut tant que les deux réseaux ont un serveur réseau dans une baie alimentée.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use super::Engine;
use crate::medium::ServerKind;
use crate::resource::ResourceKey;
use crate::topology::{DeviceId, DeviceKind, NetworkId};

/// Les lignes gardées dans le journal d'un lien.
pub const JOURNAL_LINES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LinkId(pub u64);

/// Un objet partagé.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemShare {
    pub key: ResourceKey,
    /// L'ami peut aussi y ranger (lecture et écriture).
    pub write: bool,
    /// L'ami en voit au plus autant à la fois, et n'en range pas au-delà.
    pub cap: Option<u128>,
}

/// Ce qu'un côté partage avec l'autre.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shares {
    pub items: Vec<ItemShare>,
    /// Ses fabricateurs et automates que les commandes de l'ami peuvent utiliser.
    pub machines: BTreeSet<DeviceId>,
    /// Les cœurs prêtés aux commandes de l'ami.
    pub cores: u32,
}

impl Shares {
    pub fn item(&self, key: ResourceKey) -> Option<&ItemShare> {
        self.items.iter().find(|share| share.key == key)
    }
}

/// Ce que note le journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareEvent {
    /// Pris dans le stock de l'autre.
    Took,
    /// Rangé dans le stock de l'autre.
    Stored,
    /// Fabriqué sur une machine de l'autre.
    Crafted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareEntry {
    pub tick: u64,
    /// Le réseau qui a pris, rangé ou fait fabriquer.
    pub by: NetworkId,
    pub event: ShareEvent,
    pub key: ResourceKey,
    pub amount: u128,
}

/// Un lien entre deux réseaux.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub networks: [NetworkId; 2],
    /// Ce que chaque côté partage avec l'autre : `shares[0]` est ce que `networks[0]` partage.
    pub shares: [Shares; 2],
    /// Coupé : plus rien de neuf ne passe ; le lien disparaît quand ses lots ont fini.
    pub cut: bool,
    pub journal: VecDeque<ShareEntry>,
}

impl Link {
    fn side(&self, network: NetworkId) -> Option<usize> {
        self.networks.iter().position(|&id| id == network)
    }

    /// L'autre réseau du lien.
    pub fn other(&self, network: NetworkId) -> Option<NetworkId> {
        Some(self.networks[1 - self.side(network)?])
    }

    /// Ce que l'autre côté partage avec `network`.
    pub fn shared_with(&self, network: NetworkId) -> Option<&Shares> {
        Some(&self.shares[1 - self.side(network)?])
    }

    fn note(&mut self, entry: ShareEntry) {
        if let Some(last) = self.journal.back_mut()
            && (last.tick, last.by, last.event, last.key) == (entry.tick, entry.by, entry.event, entry.key)
        {
            last.amount += entry.amount;
            return;
        }
        self.journal.push_back(entry);
        while self.journal.len() > JOURNAL_LINES {
            self.journal.pop_front();
        }
    }
}

/// Pourquoi deux réseaux ne se relient pas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkError {
    SameNetwork,
    /// Un des réseaux n'existe pas (ou n'a pas d'identifiant : ni baie ni PC).
    UnknownNetwork,
    /// Un des réseaux n'a pas de serveur réseau dans une baie alimentée.
    NoNetworkServer,
    AlreadyLinked,
}

/// Les liens actifs, recalculés à chaque tick : pour chaque réseau (son rang dans la
/// topologie), ses partenaires (lien, rang du partenaire).
#[derive(Debug, Default)]
pub(super) struct LinkCache {
    partners: HashMap<usize, Vec<(LinkId, usize)>>,
    /// Les rangs des réseaux reliés, liens coupés compris (pour les lots qui finissent).
    linked: Vec<(usize, usize)>,
}

impl Engine {
    // --- Liens ----------------------------------------------------------------------------------

    /// Relie deux réseaux, qui ont chacun un serveur réseau dans une baie alimentée.
    pub fn link_networks(&mut self, a: NetworkId, b: NetworkId) -> Result<LinkId, LinkError> {
        if a == b {
            return Err(LinkError::SameNetwork);
        }
        let (Some(first), Some(second)) = (self.network_index_of_id(a), self.network_index_of_id(b)) else {
            return Err(LinkError::UnknownNetwork);
        };
        if !self.has_network_server(first) || !self.has_network_server(second) {
            return Err(LinkError::NoNetworkServer);
        }
        if self.links.values().any(|link| !link.cut && link.side(a).is_some() && link.side(b).is_some()) {
            return Err(LinkError::AlreadyLinked);
        }
        let id = LinkId(self.next_link);
        self.next_link += 1;
        self.links.insert(id, Link { networks: [a, b], shares: Default::default(), cut: false, journal: VecDeque::new() });
        self.refresh_links();
        self.journal_reset();
        Ok(id)
    }

    /// Ce que `from` partage avec l'autre côté du lien. Faux pour un lien coupé ou inconnu.
    pub fn set_shares(&mut self, link: LinkId, from: NetworkId, shares: Shares) -> bool {
        let Some(link) = self.links.get_mut(&link).filter(|link| !link.cut) else { return false };
        let Some(side) = link.side(from) else { return false };
        link.shares[side] = shares;
        self.journal_reset();
        true
    }

    /// Coupe un lien : plus rien de neuf ne passe ; les lots partis sur les machines de l'autre
    /// finissent, puis le lien disparaît.
    pub fn cut_link(&mut self, link: LinkId) -> bool {
        let Some(link) = self.links.get_mut(&link) else { return false };
        link.cut = true;
        self.refresh_links();
        self.journal_reset();
        true
    }

    pub fn link(&self, id: LinkId) -> Option<&Link> {
        self.links.get(&id)
    }

    pub fn links(&self) -> impl Iterator<Item = (LinkId, &Link)> {
        self.links.iter().map(|(&id, link)| (id, link))
    }

    /// Les liens d'un réseau, coupés compris.
    pub fn links_of(&self, network: NetworkId) -> Vec<LinkId> {
        self.links.iter().filter(|(_, link)| link.side(network).is_some()).map(|(&id, _)| id).collect()
    }

    pub(crate) fn link_counter(&self) -> u64 {
        self.next_link
    }

    pub(crate) fn set_link_counter(&mut self, next: u64) {
        self.next_link = self.next_link.max(next);
    }

    pub(crate) fn restore_link(&mut self, id: LinkId, link: Link) {
        self.next_link = self.next_link.max(id.0 + 1);
        self.links.insert(id, link);
    }

    // --- Ce que voit un réseau ------------------------------------------------------------------

    /// Le rang dans la topologie du réseau qui porte cet identifiant.
    pub(super) fn network_index_of_id(&self, id: NetworkId) -> Option<usize> {
        self.topology.networks().iter().position(|network| network.id == Some(id))
    }

    /// Le réseau de cet appareil a-t-il un serveur réseau dans une baie alimentée ?
    pub fn network_has_network_server(&self, id: DeviceId) -> Option<bool> {
        Some(self.has_network_server(self.topology.network_index(id)?))
    }

    /// Le réseau a-t-il un serveur réseau dans une baie alimentée ?
    pub fn has_network_server(&self, network: usize) -> bool {
        self.heat.keys().any(|&rack| {
            self.topology.network_index(rack) == Some(network)
                && self
                    .devices
                    .get(&rack)
                    .is_some_and(|device| device.powered && device.servers.contains(&Some(ServerKind::Network)))
        })
    }

    /// Recalcule les liens actifs : à chaque tick, après l'énergie et la chaleur.
    pub(super) fn refresh_links(&mut self) {
        self.link_cache = LinkCache::default();
        if self.links.is_empty() {
            return;
        }
        let mut cache = LinkCache::default();
        for (&id, link) in &self.links {
            let (Some(a), Some(b)) = (self.network_index_of_id(link.networks[0]), self.network_index_of_id(link.networks[1])) else {
                continue;
            };
            cache.linked.push((a, b));
            if link.cut || !self.has_network_server(a) || !self.has_network_server(b) {
                continue;
            }
            cache.partners.entry(a).or_default().push((id, b));
            cache.partners.entry(b).or_default().push((id, a));
        }
        self.link_cache = cache;
    }

    /// Les terminaux relisent tout leur stock quand ce que partage un lien change.
    fn journal_reset(&mut self) {
        self.stock_epoch += 1;
        self.journal_start += self.journal.len() as u64;
        self.journal.clear();
    }

    /// Les partenaires actifs d'un réseau : (lien, rang du partenaire).
    pub(super) fn partners(&self, network: usize) -> &[(LinkId, usize)] {
        self.link_cache.partners.get(&network).map_or(&[], Vec::as_slice)
    }

    /// Deux réseaux reliés, même par un lien coupé dont des lots finissent.
    pub(super) fn linked(&self, a: usize, b: usize) -> bool {
        self.link_cache.linked.iter().any(|&(x, y)| (x, y) == (a, b) || (x, y) == (b, a))
    }

    pub(super) fn id_of(&self, network: usize) -> Option<NetworkId> {
        self.topology.networks().get(network)?.id
    }

    /// Ce qu'un partenaire partage avec ce réseau, par le lien `link`.
    fn shares_for(&self, link: LinkId, network: usize) -> Option<&Shares> {
        self.links.get(&link)?.shared_with(self.id_of(network)?)
    }

    /// Ce que le réseau voit de cet objet chez ses partenaires.
    pub(super) fn shared_amount(&self, network: usize, key: ResourceKey) -> u128 {
        self.partners(network)
            .iter()
            .filter_map(|&(link, partner)| {
                let share = self.shares_for(link, network)?.item(key)?;
                let amount = self.amount_own(partner, key);
                Some(share.cap.map_or(amount, |cap| amount.min(cap)))
            })
            .sum()
    }

    /// Les objets que le réseau voit chez ses partenaires, pour un stock complet.
    pub(super) fn shared_stock(&self, network: usize, stock: &mut BTreeMap<ResourceKey, u128>) {
        for &(link, partner) in self.partners(network) {
            let Some(shares) = self.shares_for(link, network) else { continue };
            for share in &shares.items {
                let amount = self.amount_own(partner, share.key);
                let amount = share.cap.map_or(amount, |cap| amount.min(cap));
                if amount > 0 {
                    *stock.entry(share.key).or_insert(0) += amount;
                }
            }
        }
    }

    /// Prend jusqu'à `max` objets `key` chez les partenaires du réseau, dans les plafonds. Le
    /// journal du lien le note.
    pub(super) fn take_shared(&mut self, network: usize, key: ResourceKey, max: u128) -> u128 {
        let mut left = max;
        let partners = self.partners(network).to_vec();
        let by = self.id_of(network);
        for (link, partner) in partners {
            if left == 0 {
                break;
            }
            let Some(share) = self.shares_for(link, network).and_then(|shares| shares.item(key)).copied() else { continue };
            let visible = self.amount_own(partner, key);
            let can = share.cap.map_or(visible, |cap| visible.min(cap)).min(left);
            let got = self.extract_own(partner, key, can);
            if got > 0 {
                left -= got;
                self.note(link, by, ShareEvent::Took, key, got);
            }
        }
        max - left
    }

    /// Range chez les partenaires qui ouvrent cet objet en écriture ce que le réseau n'a pas
    /// pu garder, sous leur plafond.
    pub(super) fn store_shared(&mut self, network: usize, key: ResourceKey, amount: u128) -> u128 {
        let mut left = amount;
        let partners = self.partners(network).to_vec();
        let by = self.id_of(network);
        for (link, partner) in partners {
            if left == 0 {
                break;
            }
            let Some(share) = self.shares_for(link, network).and_then(|shares| shares.item(key)).copied() else { continue };
            if !share.write {
                continue;
            }
            let room = share.cap.map_or(left, |cap| cap.saturating_sub(self.amount_own(partner, key))).min(left);
            let stored = self.store_own(partner, key, room);
            if stored > 0 {
                left -= stored;
                self.note(link, by, ShareEvent::Stored, key, stored);
            }
        }
        amount - left
    }

    /// Pour un port : un support d'un partenaire d'où sortir cet objet partagé (spec 11.3).
    pub(super) fn shared_source(&self, network: usize, key: ResourceKey) -> Option<super::Slot> {
        self.partners(network).iter().find_map(|&(link, partner)| {
            let share = self.shares_for(link, network)?.item(key)?;
            let visible = share.cap.map_or(true, |cap| cap > 0);
            if visible { self.export_source(partner, key) } else { None }
        })
    }

    /// Pour un port : un support d'un partenaire qui ouvre cet objet en écriture et a encore de
    /// la place sous son plafond.
    pub(super) fn shared_target(&mut self, network: usize, key: ResourceKey) -> Option<super::Slot> {
        let partners = self.partners(network).to_vec();
        for (link, partner) in partners {
            let Some(share) = self.shares_for(link, network).and_then(|shares| shares.item(key)).copied() else { continue };
            if !share.write || share.cap.is_some_and(|cap| self.amount_own(partner, key) >= cap) {
                continue;
            }
            if let Some(slot) = self.import_target(partner, key) {
                return Some(slot);
            }
        }
        None
    }

    /// Un transfert du réseau `network` lit ou écrit-il encore à bon droit un support du réseau
    /// `peer` ? Vrai dans son propre réseau ; chez un partenaire, tant que l'objet est partagé
    /// (en écriture pour y ranger, et sous le plafond).
    pub(super) fn may_reach(&self, network: usize, peer: usize, key: ResourceKey, write: bool) -> bool {
        if network == peer {
            return true;
        }
        self.partners(network).iter().any(|&(link, partner)| {
            partner == peer
                && self.shares_for(link, network).and_then(|shares| shares.item(key)).is_some_and(|share| {
                    !write || (share.write && share.cap.is_none_or(|cap| self.amount_own(peer, key) < cap))
                })
        })
    }

    /// La place qu'un plafond laisse chez un partenaire pour y ranger cet objet ; `None` sans
    /// plafond (ou dans son propre réseau).
    pub(super) fn share_room(&self, network: usize, peer: usize, key: ResourceKey) -> Option<u128> {
        if network == peer {
            return None;
        }
        let &(link, _) = self.partners(network).iter().find(|&&(_, partner)| partner == peer)?;
        let cap = self.shares_for(link, network)?.item(key)?.cap?;
        Some(cap.saturating_sub(self.amount_own(peer, key)))
    }

    /// Un port a déplacé des objets chez un partenaire : le journal du lien le note.
    pub(super) fn note_transfer(&mut self, network: usize, peer: usize, key: ResourceKey, amount: u128, stored: bool) {
        if network == peer || amount == 0 {
            return;
        }
        let Some(link) = self.partners(network).iter().find(|&&(_, partner)| partner == peer).map(|&(link, _)| link) else { return };
        let by = self.id_of(network);
        self.note(link, by, if stored { ShareEvent::Stored } else { ShareEvent::Took }, key, amount);
    }

    /// Les machines que les partenaires prêtent à ce réseau.
    pub(super) fn shared_machines(&self, network: usize) -> Vec<DeviceId> {
        self.partners(network)
            .iter()
            .filter_map(|&(link, partner)| Some((self.shares_for(link, network)?, partner)))
            .flat_map(|(shares, partner)| {
                shares.machines.iter().copied().filter(move |&machine| {
                    self.topology.network_index(machine) == Some(partner)
                        && self
                            .devices
                            .get(&machine)
                            .is_some_and(|device| matches!(device.kind, DeviceKind::Fabricator(_) | DeviceKind::Automate))
                })
            })
            .collect()
    }

    /// Les cœurs que les partenaires prêtent à ce réseau : (rang du partenaire, nombre).
    pub(super) fn lent_cores(&self, network: usize) -> Vec<(usize, u32)> {
        self.partners(network)
            .iter()
            .filter_map(|&(link, partner)| Some((partner, self.shares_for(link, network)?.cores)))
            .filter(|&(_, cores)| cores > 0)
            .collect()
    }

    /// Un lot a fini sur une machine d'un autre réseau que sa baie : le journal du lien le note.
    pub(super) fn note_crafted(&mut self, machine: DeviceId, rack: DeviceId, outputs: &BTreeMap<ResourceKey, u128>) {
        if self.links.is_empty() {
            return;
        }
        let (Some(at), Some(from)) = (self.topology.network_index(machine), self.topology.network_index(rack)) else { return };
        if at == from {
            return;
        }
        let (Some(owner), Some(by)) = (self.id_of(at), self.id_of(from)) else { return };
        let Some(link) = self.links.iter().find(|(_, link)| link.side(owner).is_some() && link.side(by).is_some()).map(|(&id, _)| id)
        else {
            return;
        };
        for (&key, &amount) in outputs {
            self.note(link, Some(by), ShareEvent::Crafted, key, amount);
        }
    }

    fn note(&mut self, link: LinkId, by: Option<NetworkId>, event: ShareEvent, key: ResourceKey, amount: u128) {
        let tick = self.ticks;
        if let (Some(link), Some(by)) = (self.links.get_mut(&link), by) {
            link.note(ShareEntry { tick, by, event, key, amount });
        }
    }

    /// Les liens coupés disparaissent quand plus aucun lot ne travaille sur une machine de
    /// l'autre côté.
    pub(super) fn tidy_links(&mut self) {
        if !self.links.values().any(|link| link.cut) {
            return;
        }
        let crossing: Vec<(NetworkId, NetworkId)> = self
            .lot_networks()
            .into_iter()
            .filter(|(a, b)| a != b)
            .filter_map(|(a, b)| Some((self.id_of(a)?, self.id_of(b)?)))
            .collect();
        let before = self.links.len();
        self.links.retain(|_, link| {
            !link.cut || crossing.iter().any(|&(a, b)| link.side(a).is_some() && link.side(b).is_some())
        });
        if self.links.len() != before {
            self.refresh_links();
        }
    }
}
