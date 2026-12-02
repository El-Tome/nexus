//! L'état de Nexus par niveau, et le lien entre les événements du jeu et le moteur.
//!
//! Règle de verrouillage (conception, « Multithreading ») : aucun verrou n'est tenu pendant un
//! appel au jeu qui pourrait relancer un hook de Nexus. Pendant son tick, un niveau est sorti de
//! la table ; les changements de blocs arrivent dans une file à part.

use std::collections::HashMap;
use std::sync::Mutex;

use mod_api::{
    BlockClick, Capability, Host, HostTransaction, InteractionResult, ItemResource,
    ResourceHandler, ServerHost, ENTITY_ITEMS,
};
use nexus_engine::{
    Balance, CableKind, Compute, DeviceKind, Engine, ExternalId, Externals, Medium, MediumFamily,
    Pos, ResourceKey, Tier,
};

use crate::indicators::Indicators;
use crate::items::{self, ItemTable};
use crate::persist::{LEVEL, MediumRecord, SavedLevel};

/// Ce que Nexus reconnaît dans un bloc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Element {
    Cable(Tier),
    Drive,
}

impl Element {
    pub fn of_block(id: &str) -> Option<Element> {
        match id {
            "nexus:copper_cable_1" => Some(Element::Cable(Tier::One)),
            "nexus:copper_cable_2" => Some(Element::Cable(Tier::Two)),
            "nexus:copper_cable_3" => Some(Element::Cable(Tier::Three)),
            "nexus:desktop_drive" => Some(Element::Drive),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Change {
    Placed(Element),
    Removed(Element),
}

/// Un niveau chargé.
pub struct Level {
    pub engine: Engine,
    pub items: ItemTable,
    /// Les joueurs qui ont lancé un transfert, vus comme des inventaires extérieurs.
    pub players: HashMap<ExternalId, u128>,
    /// Supports sortis d'un lecteur cassé, en attente de tomber au sol.
    drops: Vec<(Pos, Medium)>,
    /// À réécrire dans la sauvegarde à la fin du tick.
    dirty: bool,
    /// La sauvegarde n'a pas pu être lue : on n'écrit rien par-dessus.
    read_only: bool,
    /// Le voyant rouge des câbles hors de portée.
    indicators: Indicators,
}

impl Level {
    fn load(host: &mut dyn ServerHost) -> Level {
        let mut items = ItemTable::default();
        let saved = LEVEL.get(host, mod_api::Holder::Level);
        let empty = || Engine::new(Balance::default());
        let (mut engine, drops, read_only) = match saved {
            Ok(saved) => {
                let (state, drops) = saved.restore(host_ref(host), &mut items);
                match Engine::from_state(Balance::default(), state) {
                    Ok(engine) => (engine, drops, false),
                    Err(error) => {
                        eprintln!("[nexus] sauvegarde incohérente ({error:?}) : le niveau reste en lecture seule");
                        (empty(), drops, true)
                    }
                }
            }
            Err(error) => {
                eprintln!("[nexus] sauvegarde illisible ({error:?}) : le niveau reste en lecture seule");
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
        }
    }

    fn save(&mut self, host: &mut dyn ServerHost) {
        if self.read_only {
            return;
        }
        let saved = SavedLevel::of(&self.engine.state(), &self.drops, &self.items);
        if let Err(error) = LEVEL.set(host, mod_api::Holder::Level, saved) {
            eprintln!("[nexus] écriture de la sauvegarde refusée : {error:?}");
        }
        self.dirty = false;
    }

    fn apply(&mut self, pos: Pos, change: Change) {
        match change {
            Change::Placed(Element::Cable(tier)) => {
                let _ = self.engine.place_cable(pos, CableKind::Copper(tier));
            }
            Change::Placed(Element::Drive) => {
                let _ = self.engine.place_device(pos, DeviceKind::DesktopDrive);
            }
            Change::Removed(Element::Cable(_)) => {
                self.engine.remove_cable(pos);
            }
            Change::Removed(Element::Drive) => {
                if let Some(removed) = self.engine.device_at(pos).and_then(|id| self.engine.remove_device(id)) {
                    self.drops.extend(removed.media.into_iter().map(|medium| (pos, medium)));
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
        for (pos, medium) in pending {
            let record = MediumRecord::of(&medium, &self.items);
            let spawned = items::floppy_stack(host_ref(host), &record).and_then(|stack| {
                let (x, y, z) = (f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5);
                level.spawn_item(host, x, y, z, stack, 10).ok().flatten()
            });
            if spawned.is_none() {
                self.drops.push((pos, medium));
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
}

/// `&mut dyn ServerHost` vu comme `&dyn Host`.
pub fn host_ref(host: &mut dyn ServerHost) -> &dyn Host {
    host
}

#[derive(Default)]
pub struct World {
    levels: Mutex<HashMap<&'static str, Level>>,
    pending: Mutex<Vec<(&'static str, Pos, Change)>>,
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
        let mut level = taken.unwrap_or_else(|| Level::load(host));
        let changes: Vec<(Pos, Change)> = {
            let mut pending = self.pending.lock().expect("file des changements");
            let (mine, others): (Vec<_>, Vec<_>) = pending.drain(..).partition(|(d, _, _)| *d == dimension);
            *pending = others;
            mine.into_iter().map(|(_, pos, change)| (pos, change)).collect()
        };
        for (pos, change) in changes {
            level.apply(pos, change);
        }
        level.drop_media(host);
        let report = {
            let mut inventories = PlayerInventories { host, players: &level.players, items: &level.items };
            level.engine.tick(&mut inventories)
        };
        if !report.moved.is_empty() || !report.finished.is_empty() {
            level.dirty = true;
        }
        level.indicators.sync(host, &mut level.engine);
        if level.dirty {
            level.save(host);
        }
        self.levels.lock().expect("niveaux").insert(dimension, level);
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

    /// Clic droit sur un lecteur avec une disquette : elle entre dans le premier emplacement libre.
    pub fn insert_floppy(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
        let stack = click.stack?;
        let tier = items::floppy_tier(host_ref(host), stack)?;
        if stack.count() != 1 {
            return Some(InteractionResult::Fail);
        }
        let dimension = host.dimension();
        let pos = Pos::new(click.pos[0], click.pos[1], click.pos[2]);
        let free = self.with_level(dimension, |level| {
            let id = level.engine.device_at(pos)?;
            let index = level.engine.device(id)?.slots().iter().position(Option::is_none)?;
            Some((id, index))
        });
        let Some(Some((id, index))) = free else {
            return Some(InteractionResult::Fail);
        };
        let contents = items::floppy_contents(stack);
        // D'abord retirer la disquette de la main, ensuite seulement la mettre dans le lecteur.
        let player = host.player(click.player)?;
        let slot = match click.hand {
            mod_api::Hand::Main => player.selected_slot(host_ref(host))? as u32,
            mod_api::Hand::Off => 40,
        };
        player.set_inventory_slot(host, slot, None).ok()?;
        let record = MediumRecord { family: MediumFamily::Floppy, tier, contents };
        let inserted = self.with_level(dimension, |level| {
            let medium = record.restore(host_ref(host), &mut level.items);
            let result = level.engine.insert_medium(id, index, medium);
            level.mark_dirty();
            result
        });
        if let Some(Err(medium)) = inserted {
            // Impossible en pratique (l'emplacement était libre au même tick) ; on rend la disquette.
            eprintln!("[nexus] emplacement pris entre-temps, disquette rendue");
            self.give_back(host, click.player, dimension, medium);
        }
        Some(InteractionResult::Success)
    }

    /// Clic droit main vide sur un lecteur : le dernier support occupé revient au joueur.
    pub fn eject_floppy(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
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
        self.give_back(host, click.player, dimension, medium);
        Some(InteractionResult::Success)
    }

    /// Donne un support au joueur ; s'il ne peut pas le recevoir, le support tombe au sol plus
    /// tard avec les autres supports en attente.
    fn give_back(&self, host: &mut dyn ServerHost, uuid: u128, dimension: &str, medium: Medium) {
        let record = self.with_level(dimension, |level| MediumRecord::of(&medium, &level.items));
        let given = record
            .as_ref()
            .and_then(|record| items::floppy_stack(host_ref(host), record))
            .zip(host.player(uuid))
            .is_some_and(|(stack, player)| player.give_stack(host, stack).is_ok());
        if !given {
            let pos = host
                .player(uuid)
                .and_then(|player| player.entity().block_position(host_ref(host)))
                .map_or(Pos::new(0, 0, 0), |[x, y, z]| Pos::new(x, y, z));
            self.with_level(dimension, |level| {
                level.drops.push((pos, medium));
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

/// Les inventaires des joueurs, vus par le moteur : seulement le sac et la barre (0 à 35), jamais
/// l'armure ni la seconde main.
struct PlayerInventories<'a> {
    host: &'a mut dyn ServerHost,
    players: &'a HashMap<ExternalId, u128>,
    items: &'a ItemTable,
}

const BAG: std::ops::Range<usize> = 0..36;

impl PlayerInventories<'_> {
    fn open(&mut self, inventory: ExternalId, key: ResourceKey) -> Option<(Capability<dyn ResourceHandler<ItemResource>>, ItemResource)> {
        let uuid = *self.players.get(&inventory)?;
        let resource = self.items.resource(key)?.clone();
        let player = self.host.player(uuid)?;
        let handler = player.entity().capability(self.host, &ENTITY_ITEMS, ())?;
        Some((handler, resource))
    }
}

fn clamp(amount: u128) -> u32 {
    u32::try_from(amount).unwrap_or(u32::MAX)
}

impl Externals for PlayerInventories<'_> {
    fn available(&mut self, inventory: ExternalId, key: ResourceKey, max: u128) -> u128 {
        let Some((handler, resource)) = self.open(inventory, key) else { return 0 };
        let mut total = 0u128;
        for index in BAG {
            if handler.resource(self.host, index).as_ref() == Some(&resource) {
                total += u128::from(handler.amount(self.host, index));
            }
        }
        total.min(max)
    }

    fn space(&mut self, inventory: ExternalId, key: ResourceKey, max: u128) -> u128 {
        let Some((handler, resource)) = self.open(inventory, key) else { return 0 };
        let want = clamp(max);
        // Essai à blanc : la transaction est annulée.
        let trial: Result<(), u32> = self.host.transaction(|host, tx| {
            let mut fitted = 0u32;
            for index in BAG {
                if fitted < want {
                    fitted += handler.insert(host, tx, index, &resource, want - fitted);
                }
            }
            Err(fitted)
        });
        trial.err().map_or(0, u128::from)
    }

    fn take(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128 {
        let Some((handler, resource)) = self.open(inventory, key) else { return 0 };
        let want = clamp(amount);
        let taken: Result<u32, ()> = self.host.transaction(|host, tx| {
            let mut taken = 0u32;
            for index in BAG {
                if taken < want {
                    taken += handler.extract(host, tx, index, &resource, want - taken);
                }
            }
            Ok(taken)
        });
        taken.map_or(0, u128::from)
    }

    fn put(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128 {
        let Some((handler, resource)) = self.open(inventory, key) else { return 0 };
        let want = clamp(amount);
        let put: Result<u32, ()> = self.host.transaction(|host, tx| {
            let mut put = 0u32;
            for index in BAG {
                if put < want {
                    put += handler.insert(host, tx, index, &resource, want - put);
                }
            }
            Ok(put)
        });
        put.map_or(0, u128::from)
    }
}

