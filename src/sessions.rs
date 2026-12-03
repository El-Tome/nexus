//! Les terminaux ouverts, côté serveur (spec 10) : chaque joueur qui regarde un PC reçoit le
//! stock de son réseau, puis seulement ce qui change, avec ce que le réseau sait fabriquer ; le
//! plan de son onglet craft quand il est calculé ; et l'énergie et les commandes du réseau
//! pour l'onglet état, une fois par seconde quand elles changent.

use std::collections::{HashMap, HashSet};

use mod_api::{ServerHost, Tag};
use nexus_engine::{
    DeviceId, Engine, NetworkId, NoRemote, OrderId, PlanId, PlanOutcome, PlanStatus, Pos, RemoteStock, ResourceKey, StockCursor,
};

use crate::crafting::{self, line_kind, plan_state};
use crate::items::ItemTable;
use crate::log;
use crate::net::{self, CraftUpdate, OrderLine, ShareUpdate, StatusUpdate, TerminalUpdate, MAX_ENTRIES};
use crate::world::SatelliteEnd;
use crate::terminal::Action;

/// Les écarts partent tous les tant de ticks (5 fois par seconde).
const SYNC_TICKS: u64 = 4;

/// Un joueur qui a le terminal d'un PC ouvert.
struct Session {
    player: u128,
    pos: Pos,
    /// Où en est ce joueur dans le journal du stock ; `None` : tout est à envoyer.
    cursor: Option<StockCursor>,
    /// Ce que son client sait : la quantité envoyée pour chaque type, et les types dont il a
    /// l'identité.
    sent: HashMap<ResourceKey, u128>,
    known: HashSet<ResourceKey>,
    /// Le brouillon de l'onglet programmes.
    draft: crate::programs::Draft,
    /// Ce que son client sait fabriquer.
    craftable: Vec<ResourceKey>,
    /// L'onglet craft : l'objet choisi, le plan demandé et le dernier état envoyé.
    selected: Option<ResourceKey>,
    plan: Option<PlanId>,
    amount: u128,
    craft_state: u8,
    /// Le dernier onglet état envoyé.
    status: Option<StatusUpdate>,
    /// L'onglet partage : le message de la dernière action, le dernier code d'invitation, et
    /// le dernier onglet envoyé (`None` : à renvoyer tout de suite).
    share_message: String,
    share_code: u32,
    share: Option<ShareUpdate>,
}

#[derive(Default)]
pub struct Sessions {
    list: Vec<Session>,
}

impl Sessions {
    /// Ouvre la session d'un joueur. Renvoie le plan de son ancienne session, à oublier.
    pub fn open(&mut self, player: u128, pos: Pos) -> Option<PlanId> {
        let old = self.close(player);
        self.list.push(Session {
            player,
            pos,
            cursor: None,
            sent: HashMap::new(),
            known: HashSet::new(),
            draft: crate::programs::Draft::default(),
            craftable: Vec::new(),
            selected: None,
            plan: None,
            amount: 1,
            craft_state: plan_state::NONE,
            status: None,
            share_message: String::new(),
            share_code: 0,
            share: None,
        });
        old
    }

    /// Le résultat d'une action de l'onglet partage : l'onglet repart au prochain envoi.
    pub fn share_notice(&mut self, player: u128, message: String, code: u32) {
        if let Some(session) = self.list.iter_mut().find(|session| session.player == player) {
            session.share_message = message;
            session.share_code = code;
            session.share = None;
        }
    }

    /// Le terminal de ce joueur passe par une autre machine (la borne Wi-Fi la plus proche d'un
    /// smartphone), sans rien perdre de sa session.
    pub fn retarget(&mut self, player: u128, pos: Pos) {
        if let Some(session) = self.list.iter_mut().find(|session| session.player == player) {
            session.pos = pos;
        }
    }

    /// Le brouillon de programme de ce joueur, s'il a un terminal ouvert.
    pub fn draft(&mut self, player: u128) -> Option<&mut crate::programs::Draft> {
        self.list.iter_mut().find(|session| session.player == player).map(|session| &mut session.draft)
    }

    /// Lance le plan de ce joueur ; ce qui manque se prend dans `remote` (l'autre dimension, par
    /// satellite). Le joueur reçoit le nouvel état tout de suite.
    pub fn launch(&mut self, host: &mut dyn ServerHost, engine: &mut Engine, items: &ItemTable, player: u128, remote: &mut dyn RemoteStock) {
        let Some(session) = self.list.iter_mut().find(|session| session.player == player) else { return };
        let Some(plan) = session.plan else { return };
        session.launch(engine, plan, remote);
        session.send_craft(host, engine, items);
    }

    /// Le PC (ou la borne) par lequel passe le terminal de ce joueur.
    pub fn pos_of(&self, player: u128) -> Option<Pos> {
        self.list.iter().find(|session| session.player == player).map(|session| session.pos)
    }

    /// Ferme la session d'un joueur. Renvoie son plan, à oublier.
    pub fn close(&mut self, player: u128) -> Option<PlanId> {
        let plan = self.list.iter().find(|session| session.player == player).and_then(|session| session.plan);
        self.list.retain(|session| session.player != player);
        plan
    }

    /// Un clic de l'onglet craft ou de l'onglet état : choisir un objet, calculer son plan, le
    /// lancer, annuler une commande. Le joueur reçoit le nouvel état tout de suite.
    pub fn craft_action(&mut self, host: &mut dyn ServerHost, engine: &mut Engine, items: &ItemTable, player: u128, action: Action) {
        let Some(session) = self.list.iter_mut().find(|session| session.player == player) else { return };
        let Some(device) = engine.device_at(session.pos) else { return };
        match action {
            Action::Select(key) => {
                if let Some(plan) = session.plan.take() {
                    engine.forget_plan(plan);
                }
                session.selected = Some(ResourceKey(key));
                session.craft_state = plan_state::NONE;
            }
            Action::Compute(amount) => {
                let Some(key) = session.selected else { return };
                if let Some(plan) = session.plan.take() {
                    engine.forget_plan(plan);
                }
                session.amount = u128::from(amount.max(1));
                // Le plan compte aussi ce que le réseau voit par satellite (spec 11.1).
                session.plan = engine.request_plan_remote(device, key, session.amount);
                session.craft_state = if session.plan.is_some() { plan_state::COMPUTING } else { plan_state::NO_NETWORK };
            }
            Action::Launch => {
                let Some(plan) = session.plan else { return };
                session.launch(engine, plan, &mut NoRemote);
            }
            Action::CancelOrder(order) => {
                if engine.network_orders(device).contains(&OrderId(u64::from(order))) {
                    engine.cancel_order(OrderId(u64::from(order)));
                }
                session.status = None;
                return;
            }
            Action::ContinueOrder(order) => {
                if engine.network_orders(device).contains(&OrderId(u64::from(order))) {
                    engine.continue_order(OrderId(u64::from(order)));
                }
                session.status = None;
                return;
            }
            _ => return,
        }
        session.send_craft(host, engine, items);
    }

    /// Après le tick du moteur : envoie à chaque joueur ce qui a changé, et oublie le journal
    /// que plus personne ne lit.
    pub fn sync(
        &mut self,
        host: &mut dyn ServerHost,
        engine: &mut Engine,
        items: &ItemTable,
        owners: &HashMap<NetworkId, u128>,
        satellites: &[SatelliteEnd],
    ) {
        if self.list.is_empty() {
            engine.trim_stock_journal(None);
            return;
        }
        if !engine.ticks().is_multiple_of(SYNC_TICKS) {
            return;
        }
        let Some(channel) = net::terminal() else { return };
        let mut gone = Vec::new();
        self.list.retain_mut(|session| {
            // Joueur parti, ou PC cassé : la session s'arrête.
            let (Some(player), Some(device)) = (host.player(session.player), engine.device_at(session.pos)) else {
                gone.extend(session.plan);
                return false;
            };
            for update in session.diff(engine, device, items) {
                if let Err(error) = channel.send(host, player, &update) {
                    log::warn(format!("envoi du stock refusé ({error:?}) : il repartira en entier"));
                    session.cursor = None;
                    break;
                }
            }
            // Le plan demandé, quand son calcul vient de finir.
            if let Some(code) = session.plan.and_then(|plan| engine.plan_status(plan)).map(crafting::plan_code)
                && code != session.craft_state
            {
                session.craft_state = code;
                session.send_craft(host, engine, items);
            }
            if engine.ticks().is_multiple_of(20) {
                session.send_status(host, engine, items, device);
            }
            if session.share.is_none() || engine.ticks().is_multiple_of(20) {
                session.send_share(host, engine, items, owners, satellites, device);
            }
            true
        });
        for plan in gone {
            engine.forget_plan(plan);
        }
        let oldest = self.list.iter().filter_map(|session| session.cursor).min();
        engine.trim_stock_journal(oldest);
    }
}

pub(crate) fn network_bytes(items: &ItemTable, key: ResourceKey) -> Option<Vec<u8>> {
    items.identity(key).and_then(|nbt| Tag::Compound(nbt.clone()).to_network_bytes().ok())
}

impl Session {
    fn launch(&mut self, engine: &mut Engine, plan: PlanId, remote: &mut dyn RemoteStock) {
        self.craft_state = match engine.launch_with(plan, remote) {
            Ok(_) => {
                self.plan = None;
                self.status = None;
                plan_state::LAUNCHED
            }
            Err(error) => crafting::launch_code(error),
        };
    }

    /// L'onglet craft : l'objet choisi, la quantité, et les lignes du plan s'il est calculé.
    fn send_craft(&self, host: &mut dyn ServerHost, engine: &Engine, items: &ItemTable) {
        let mut update = CraftUpdate {
            selected: self.selected.and_then(|key| network_bytes(items, key)),
            amount: u64::try_from(self.amount).unwrap_or(u64::MAX),
            status: self.craft_state,
            ..CraftUpdate::default()
        };
        let line = |key: ResourceKey, amount: u128, kind: u8| Some((network_bytes(items, key)?, u64::try_from(amount).unwrap_or(u64::MAX), kind));
        match self.plan.and_then(|plan| engine.plan_status(plan)) {
            Some(PlanStatus::Done(PlanOutcome::Ready(plan))) => {
                update.ram = u64::try_from(plan.ram).unwrap_or(u64::MAX);
                for step in &plan.steps {
                    let (product, per) = step.program.product();
                    update.lines.extend(line(product, per * step.executions, line_kind::MADE));
                }
                for &(key, amount) in &plan.from_stock {
                    update.lines.extend(line(key, amount, line_kind::FROM_STOCK));
                }
            }
            Some(PlanStatus::Done(PlanOutcome::Missing(missing))) => {
                for &(key, amount) in missing {
                    update.lines.extend(line(key, amount, line_kind::MISSING));
                }
            }
            _ => {}
        }
        let (Some(channel), Some(player)) = (net::craft(), host.player(self.player)) else { return };
        if let Err(error) = channel.send(host, player, &update) {
            log::warn(format!("envoi du plan refusé : {error:?}"));
        }
    }

    /// L'onglet partage, s'il a changé.
    fn send_share(
        &mut self,
        host: &mut dyn ServerHost,
        engine: &Engine,
        items: &ItemTable,
        owners: &HashMap<NetworkId, u128>,
        satellites: &[SatelliteEnd],
        device: DeviceId,
    ) {
        let mut update = crate::sharing::share_update(crate::world::host_ref(host), engine, items, owners, satellites, device);
        update.message = self.share_message.clone();
        update.code = self.share_code;
        if self.share.as_ref() == Some(&update) {
            return;
        }
        let (Some(channel), Some(player)) = (net::share(), host.player(self.player)) else { return };
        match channel.send(host, player, &update) {
            Ok(_) => self.share = Some(update),
            Err(error) => log::warn(format!("envoi du partage refusé : {error:?}")),
        }
    }

    /// L'onglet état, s'il a changé : la réserve d'énergie et les commandes du réseau.
    fn send_status(&mut self, host: &mut dyn ServerHost, engine: &mut Engine, items: &ItemTable, device: DeviceId) {
        let orders = engine
            .network_orders(device)
            .into_iter()
            .filter_map(|id| {
                let order = engine.order(id)?;
                let (key, amount) = order.target();
                Some(OrderLine {
                    id: id.0,
                    nbt: network_bytes(items, key)?,
                    amount: u64::try_from(amount).unwrap_or(u64::MAX),
                    state: crafting::order_state(order),
                    remaining: u64::try_from(order.remaining()).unwrap_or(u64::MAX),
                })
            })
            .collect();
        let racks = engine
            .network_heat(device)
            .into_iter()
            .map(|heat| (u16::try_from(heat.temperature).unwrap_or(u16::MAX), heat.paused))
            .collect();
        let update = StatusUpdate { energy: engine.network_energy(device), racks, orders };
        if self.status.as_ref() == Some(&update) {
            return;
        }
        let (Some(channel), Some(player)) = (net::status(), host.player(self.player)) else { return };
        match channel.send(host, player, &update) {
            Ok(_) => self.status = Some(update),
            Err(error) => log::warn(format!("envoi de l'état refusé : {error:?}")),
        }
    }

    /// Ce que le client de ce joueur doit recevoir, en paquets de taille bornée.
    fn diff(&mut self, engine: &mut Engine, device: DeviceId, items: &ItemTable) -> Vec<TerminalUpdate> {
        let now = engine.stock_cursor();
        let changes = self.cursor.and_then(|cursor| engine.stock_changes(cursor));
        self.cursor = Some(now);
        let reset = changes.is_none();
        if reset {
            self.craftable.clear();
        }
        // Ce que le réseau sait fabriquer, quand ça change : le client doit aussi connaître
        // l'identité de ce qui n'est pas en stock.
        let products = engine.network_products(device);
        let craftable = (products != self.craftable).then(|| products.clone());
        let counts: Vec<(ResourceKey, u128)> = match changes {
            None => {
                self.sent.clear();
                self.known.clear();
                engine.network_stock(device).into_iter().collect()
            }
            Some(keys) => keys
                .into_iter()
                .filter_map(|key| {
                    let amount = engine.network_amount(device, key);
                    (self.sent.get(&key).copied().unwrap_or(0) != amount).then_some((key, amount))
                })
                .collect(),
        };
        if !reset && counts.is_empty() && craftable.is_none() {
            return Vec::new();
        }
        let mut types = Vec::new();
        for &key in craftable.iter().flatten() {
            if self.known.insert(key) {
                types.extend(network_bytes(items, key).map(|bytes| (key.0, bytes)));
            }
        }
        if let Some(products) = &craftable {
            self.craftable = products.clone();
        }
        let mut craftable = craftable.map(|keys| keys.into_iter().map(|key| key.0).collect::<Vec<u32>>());
        for &(key, amount) in &counts {
            if amount > 0 && self.known.insert(key) {
                let bytes = items.identity(key).and_then(|nbt| Tag::Compound(nbt.clone()).to_network_bytes().ok());
                match bytes {
                    Some(bytes) => types.push((key.0, bytes)),
                    None => log::warn(format!("objet #{} sans identité lisible : pas affiché", key.0)),
                }
            }
            if amount == 0 {
                self.sent.remove(&key);
            } else {
                self.sent.insert(key, amount);
            }
        }
        let mut types = types.into_iter();
        let mut counts = counts.into_iter().map(|(key, amount)| (key.0, u64::try_from(amount).unwrap_or(u64::MAX)));
        let mut updates = Vec::new();
        loop {
            let types: Vec<_> = types.by_ref().take(MAX_ENTRIES).collect();
            let counts: Vec<_> = counts.by_ref().take(MAX_ENTRIES).collect();
            if types.is_empty() && counts.is_empty() && !updates.is_empty() {
                break;
            }
            updates.push(TerminalUpdate { reset: reset && updates.is_empty(), types, counts, craftable: craftable.take() });
        }
        updates
    }
}
