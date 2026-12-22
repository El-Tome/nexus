//! `nexus-api` côté Nexus : chaque appareil répond à la capacité `nexus:network` par une
//! poignée sur son réseau (voir `src/nexus_api/lib.rs`).
//!
//! La poignée ne garde que la dimension et la position de l'appareil : chaque appel relit le
//! moteur. Pendant le tick d'un niveau, son moteur est sorti de la table des niveaux ; un appel
//! qui arrive alors (une machine d'un autre mod appelée par un port de ce même niveau) trouve
//! le réseau absent et ne fait rien, sans jamais bloquer.

use std::sync::Arc;

use mod_api::{BlockSide, ItemResource, Registrar, ServerHost};
use nexus_api::{ApiError, NETWORK, NexusNetwork, OrderState, OrderView};
use nexus_engine::{LaunchError, OrderId, PlanOutcome, PlanStatus, Pos, ResourceKey};

use crate::world::World;

/// Le réseau de l'appareil en `pos`, dans `dimension`.
pub struct NetworkHandle {
    world: Arc<World>,
    dimension: String,
    pos: Pos,
}

/// Tous les blocs d'appareils Nexus répondent à `nexus:network`.
pub fn register(r: &mut dyn Registrar, world: &Arc<World>, blocks: &[&str]) {
    for id in blocks {
        let block = r.block_key(id);
        let world = world.clone();
        r.block_capability(&NETWORK, &block, move |_, _, _, _, _, offer| {
            let world = world.clone();
            offer.offer(move |host: &mut dyn ServerHost, side: BlockSide| {
                // Une dimension sans nom ne trouve aucun réseau : chaque appel répond alors une erreur.
                let dimension = side.level.dimension().id(&*host).unwrap_or_default();
                let handle: Box<dyn NexusNetwork> =
                    Box::new(NetworkHandle { world, dimension, pos: Pos::new(side.pos[0], side.pos[1], side.pos[2]) });
                handle
            });
        });
    }
}

impl NetworkHandle {
    fn key(&self, host: &mut dyn ServerHost, resource: &ItemResource) -> Result<ResourceKey, ApiError> {
        self.world.item_key(host, &self.dimension, resource).ok_or(ApiError::InvalidItem)
    }

    /// Une écriture : refusée dans une transaction ouverte, qui pourrait être annulée sans la
    /// défaire.
    fn writable(host: &mut dyn ServerHost) -> Result<(), ApiError> {
        if host.transaction_current().is_some() { Err(ApiError::InTransaction) } else { Ok(()) }
    }
}

impl NexusNetwork for NetworkHandle {
    fn network_id(&self, _: &mut dyn ServerHost) -> Option<u64> {
        self.world
            .with_level(&self.dimension, |level| level.engine.device_at(self.pos).and_then(|id| level.engine.network_id_of(id)))
            .flatten()
            .map(|id| id.0)
    }

    fn energy(&self, _: &mut dyn ServerHost) -> u64 {
        self.world
            .with_level(&self.dimension, |level| level.engine.device_at(self.pos).map(|id| level.engine.network_energy(id)))
            .flatten()
            .unwrap_or(0)
    }

    fn stock(&self, _: &mut dyn ServerHost) -> Vec<(ItemResource, u128)> {
        self.world
            .with_level(&self.dimension, |level| {
                let Some(id) = level.engine.device_at(self.pos) else { return Vec::new() };
                let stock = level.engine.network_stock(id);
                stock.into_iter().filter_map(|(key, amount)| Some((level.items.resource(key)?.clone(), amount))).collect()
            })
            .unwrap_or_default()
    }

    fn amount(&self, host: &mut dyn ServerHost, resource: &ItemResource) -> u128 {
        let Ok(key) = self.key(host, resource) else { return 0 };
        self.world
            .with_level(&self.dimension, |level| level.engine.device_at(self.pos).map(|id| level.engine.network_amount(id, key)))
            .flatten()
            .unwrap_or(0)
    }

    fn insert(&self, host: &mut dyn ServerHost, resource: &ItemResource, amount: u128) -> Result<u128, ApiError> {
        Self::writable(host)?;
        let key = self.key(host, resource)?;
        self.world
            .with_level(&self.dimension, |level| {
                let id = level.engine.device_at(self.pos).ok_or(ApiError::NoNetwork)?;
                if !level.engine.device(id).is_some_and(|device| device.powered()) {
                    return Err(ApiError::Unpowered);
                }
                let stored = level.engine.deposit(id, key, amount);
                if stored > 0 {
                    level.mark_dirty();
                }
                Ok(stored)
            })
            .unwrap_or(Err(ApiError::NoNetwork))
    }

    fn extract(&self, host: &mut dyn ServerHost, resource: &ItemResource, amount: u128) -> Result<u128, ApiError> {
        Self::writable(host)?;
        let key = self.key(host, resource)?;
        self.world
            .with_level(&self.dimension, |level| {
                let id = level.engine.device_at(self.pos).ok_or(ApiError::NoNetwork)?;
                if !level.engine.device(id).is_some_and(|device| device.powered()) {
                    return Err(ApiError::Unpowered);
                }
                let taken = level.engine.withdraw(id, key, amount);
                if taken > 0 {
                    level.mark_dirty();
                }
                Ok(taken)
            })
            .unwrap_or(Err(ApiError::NoNetwork))
    }

    fn craftable(&self, _: &mut dyn ServerHost) -> Vec<ItemResource> {
        self.world
            .with_level(&self.dimension, |level| {
                let Some(id) = level.engine.device_at(self.pos) else { return Vec::new() };
                let products = level.engine.network_products(id);
                products.into_iter().filter_map(|key| level.items.resource(key).cloned()).collect()
            })
            .unwrap_or_default()
    }

    fn request_craft(&self, host: &mut dyn ServerHost, resource: &ItemResource, amount: u128) -> Result<u64, ApiError> {
        let key = self.key(host, resource)?;
        self.world
            .with_level(&self.dimension, |level| {
                let id = level.engine.device_at(self.pos).ok_or(ApiError::NoNetwork)?;
                if !level.engine.network_products(id).contains(&key) {
                    return Err(ApiError::NotCraftable);
                }
                let plan = level.engine.plan_now(id, key, amount.max(1)).ok_or(ApiError::NoNetwork)?;
                let result = match level.engine.plan_status(plan) {
                    Some(PlanStatus::Done(PlanOutcome::Ready(_))) => match level.engine.launch(plan) {
                        Ok(order) => Ok(order.0),
                        Err(LaunchError::NoRam) => Err(ApiError::NoCompute),
                        Err(LaunchError::NoNetwork) => Err(ApiError::NoNetwork),
                        Err(_) => Err(ApiError::Missing),
                    },
                    Some(PlanStatus::Done(PlanOutcome::TooLong)) => Err(ApiError::TooLong),
                    _ => Err(ApiError::Missing),
                };
                level.engine.forget_plan(plan);
                if result.is_ok() {
                    level.mark_dirty();
                }
                result
            })
            .unwrap_or(Err(ApiError::NoNetwork))
    }

    fn order(&self, _: &mut dyn ServerHost, id: u64) -> Option<OrderView> {
        self.world
            .with_level(&self.dimension, |level| {
                let device = level.engine.device_at(self.pos)?;
                let order_id = OrderId(id);
                if !level.engine.network_orders(device).contains(&order_id) {
                    return None;
                }
                let order = level.engine.order(order_id)?;
                let (key, amount) = order.target();
                let state = match (order.state(), order.stall()) {
                    (_, Some(_)) => OrderState::Stalled,
                    (nexus_engine::OrderState::Running, None) => OrderState::Running,
                    (nexus_engine::OrderState::Delivering, None) => OrderState::Delivering,
                    (nexus_engine::OrderState::Cancelled, None) => OrderState::Cancelled,
                };
                Some(OrderView { id, target: level.items.resource(key)?.clone(), amount, state, remaining: order.remaining() })
            })
            .flatten()
    }

    fn cancel_order(&self, _: &mut dyn ServerHost, id: u64) -> bool {
        self.world
            .with_level(&self.dimension, |level| {
                let device = level.engine.device_at(self.pos)?;
                let order = OrderId(id);
                if !level.engine.network_orders(device).contains(&order) {
                    return Some(false);
                }
                level.engine.cancel_order(order);
                level.mark_dirty();
                Some(true)
            })
            .flatten()
            .unwrap_or(false)
    }
}

/// `/nexus api <pos>` : le réseau de l'appareil vu par la capacité publique, comme un autre mod
/// le voit.
pub fn describe(host: &mut dyn ServerHost, dimension: &str, pos: Pos) -> String {
    let Some(level) = host.level(dimension) else { return "Niveau introuvable.".to_owned() };
    let Some(network) = level.capability(host, &NETWORK, [pos.x, pos.y, pos.z], None) else {
        return "Pas d'appareil Nexus ici (aucune réponse à nexus:network).".to_owned();
    };
    let id = network.network_id(host).map_or("sans identifiant".to_owned(), |id| format!("n°{id}"));
    let energy = network.energy(host);
    let stock = network.stock(host);
    let total: u128 = stock.iter().map(|(_, amount)| amount).sum();
    let craftable = network.craftable(host).len();
    let (major, minor) = nexus_api::VERSION;
    format!(
        "nexus-api {major}.{minor} : réseau {id}, {energy} FE, {} types ({total} objets), {craftable} objet(s) fabricable(s).",
        stock.len()
    )
}
