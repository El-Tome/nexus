//! Les terminaux ouverts, côté serveur (spec 10) : chaque joueur qui regarde un PC reçoit le
//! stock de son réseau, puis seulement ce qui change.

use std::collections::{HashMap, HashSet};

use mod_api::{ItemStack, ServerHost, Tag};
use nexus_engine::{DeviceId, Engine, Pos, ResourceKey, StockCursor};

use crate::items::ItemTable;
use crate::log;
use crate::net::{self, TerminalUpdate, MAX_ENTRIES};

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
    /// La grille de l'onglet programmes.
    draft: Vec<Option<ItemStack>>,
}

#[derive(Default)]
pub struct Sessions {
    list: Vec<Session>,
}

impl Sessions {
    pub fn open(&mut self, player: u128, pos: Pos) {
        self.close(player);
        self.list.push(Session {
            player,
            pos,
            cursor: None,
            sent: HashMap::new(),
            known: HashSet::new(),
            draft: crate::programs::empty_grid(),
        });
    }

    /// La grille de programme de ce joueur, s'il a un terminal ouvert.
    pub fn draft(&mut self, player: u128) -> Option<&mut Vec<Option<ItemStack>>> {
        self.list.iter_mut().find(|session| session.player == player).map(|session| &mut session.draft)
    }

    pub fn close(&mut self, player: u128) {
        self.list.retain(|session| session.player != player);
    }

    /// Après le tick du moteur : envoie à chaque joueur ce qui a changé, et oublie le journal
    /// que plus personne ne lit.
    pub fn sync(&mut self, host: &mut dyn ServerHost, engine: &mut Engine, items: &ItemTable) {
        if self.list.is_empty() {
            engine.trim_stock_journal(None);
            return;
        }
        if engine.ticks() % SYNC_TICKS != 0 {
            return;
        }
        let Some(channel) = net::terminal() else { return };
        self.list.retain_mut(|session| {
            // Joueur parti, ou PC cassé : la session s'arrête.
            let Some(player) = host.player(session.player) else { return false };
            let Some(device) = engine.device_at(session.pos) else { return false };
            for update in session.diff(engine, device, items) {
                if let Err(error) = channel.send(host, player, &update) {
                    log::warn(format!("envoi du stock refusé ({error:?}) : il repartira en entier"));
                    session.cursor = None;
                    break;
                }
            }
            true
        });
        let oldest = self.list.iter().filter_map(|session| session.cursor).min();
        engine.trim_stock_journal(oldest);
    }
}

impl Session {
    /// Ce que le client de ce joueur doit recevoir, en paquets de taille bornée.
    fn diff(&mut self, engine: &mut Engine, device: DeviceId, items: &ItemTable) -> Vec<TerminalUpdate> {
        let now = engine.stock_cursor();
        let changes = self.cursor.and_then(|cursor| engine.stock_changes(cursor));
        self.cursor = Some(now);
        let reset = changes.is_none();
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
        if !reset && counts.is_empty() {
            return Vec::new();
        }
        let mut types = Vec::new();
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
            updates.push(TerminalUpdate { reset: reset && updates.is_empty(), types, counts });
        }
        updates
    }
}
