//! L'état de Nexus par niveau, et le lien entre les événements du jeu et le moteur.
//!
//! Règle de verrouillage (conception, « Multithreading ») : aucun verrou n'est tenu pendant un
//! appel au jeu qui pourrait relancer un hook de Nexus. Pendant son tick, un niveau est sorti de
//! la table ; les changements de blocs arrivent dans une file à part.

use std::collections::HashMap;
use std::sync::Mutex;

use mod_api::{
    BlockClick, Capability, Host, HostTransaction, InteractionResult, ItemResource, ItemStack,
    ResourceHandler, ServerHost, ENTITY_ITEMS,
};
use nexus_engine::{
    Balance, CableKind, Compute, DeviceKind, Engine, ExternalId, Externals,
    Pos, ResourceKey, Tier,
};

use crate::indicators::Indicators;
use crate::sessions::Sessions;
use crate::terminal::Action;
use crate::items::{self, ItemTable};
use crate::persist::{Drop, DropRecord, LEVEL, MediumRecord, SavedLevel};
use crate::rack::{self, RackAction};

/// Ce que Nexus reconnaît dans un bloc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Element {
    Cable(Tier),
    Drive,
    Pc,
    Rack,
    LargeRack,
    CreativeUps,
}

impl Element {
    pub fn of_block(id: &str) -> Option<Element> {
        match id {
            "nexus:copper_cable_1" => Some(Element::Cable(Tier::One)),
            "nexus:copper_cable_2" => Some(Element::Cable(Tier::Two)),
            "nexus:copper_cable_3" => Some(Element::Cable(Tier::Three)),
            "nexus:desktop_drive" => Some(Element::Drive),
            "nexus:desktop_pc" => Some(Element::Pc),
            "nexus:rack" => Some(Element::Rack),
            "nexus:large_rack" => Some(Element::LargeRack),
            "nexus:creative_ups" => Some(Element::CreativeUps),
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
    drops: Vec<(Pos, Drop)>,
    /// À réécrire dans la sauvegarde à la fin du tick.
    dirty: bool,
    /// La sauvegarde n'a pas pu être lue : on n'écrit rien par-dessus.
    read_only: bool,
    /// Le voyant rouge des câbles hors de portée.
    indicators: Indicators,
    /// Les terminaux ouverts sur les PC de ce niveau.
    sessions: Sessions,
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
            sessions: Sessions::default(),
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
            Change::Placed(Element::Pc) => {
                let _ = self.engine.place_device(pos, DeviceKind::Pc);
            }
            Change::Placed(Element::Rack) => {
                let _ = self.engine.place_device(pos, DeviceKind::Rack);
            }
            Change::Placed(Element::LargeRack) => {
                let _ = self.engine.place_device(pos, DeviceKind::LargeRack);
            }
            Change::Placed(Element::CreativeUps) => {
                let _ = self.engine.place_device(pos, DeviceKind::CreativeUps);
            }
            Change::Removed(Element::Cable(_)) => {
                self.engine.remove_cable(pos);
            }
            Change::Removed(Element::Drive | Element::Pc | Element::Rack | Element::LargeRack | Element::CreativeUps) => {
                if let Some(removed) = self.engine.device_at(pos).and_then(|id| self.engine.remove_device(id)) {
                    self.drops.extend(removed.media.into_iter().map(|medium| (pos, Drop::Medium(medium))));
                    self.drops.extend(removed.servers.into_iter().map(|(kind, media)| (pos, Drop::Server(kind, media))));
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
        for (pos, drop) in pending {
            let record = DropRecord::of(&drop, &self.items);
            let spawned = items::drop_stack(host_ref(host), &record).and_then(|stack| {
                let (x, y, z) = (f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5);
                level.spawn_item(host, x, y, z, stack, 10).ok().flatten()
            });
            if spawned.is_none() {
                self.drops.push((pos, drop));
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
        level.sessions.sync(host, &mut level.engine, &level.items);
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

    /// Clic droit sur un lecteur avec un support en main (disquette ou CD) : il entre dans le
    /// premier emplacement libre. Un support que le lecteur n'accepte pas reste en main.
    pub fn insert_medium(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
        let stack = click.stack?;
        let (family, tier) = items::medium_kind(host_ref(host), stack)?;
        if stack.count() != 1 {
            return Some(InteractionResult::Fail);
        }
        let dimension = host.dimension();
        let pos = Pos::new(click.pos[0], click.pos[1], click.pos[2]);
        let free = self.with_level(dimension, |level| {
            let id = level.engine.device_at(pos)?;
            let device = level.engine.device(id)?;
            if !level.engine.balance().accepts(device.kind(), family) {
                return None;
            }
            let index = device.slots().iter().position(Option::is_none)?;
            Some((id, index))
        });
        let Some(Some((id, index))) = free else {
            return Some(InteractionResult::Fail);
        };
        let contents = items::medium_contents(stack);
        // D'abord retirer le support de la main, ensuite seulement le mettre dans le lecteur.
        let player = host.player(click.player)?;
        let slot = match click.hand {
            mod_api::Hand::Main => player.selected_slot(host_ref(host))? as u32,
            mod_api::Hand::Off => 40,
        };
        player.set_inventory_slot(host, slot, None).ok()?;
        let record = MediumRecord { family, tier, contents };
        let inserted = self.with_level(dimension, |level| {
            let medium = record.restore(host_ref(host), &mut level.items);
            let result = level.engine.insert_medium(id, index, medium);
            level.mark_dirty();
            result
        });
        if let Some(Err(medium)) = inserted {
            // Impossible en pratique (l'emplacement était libre au même tick) ; on rend le support.
            eprintln!("[nexus] emplacement pris entre-temps, support rendu");
            self.give_back(host, click.player, dimension, Drop::Medium(medium));
        }
        Some(InteractionResult::Success)
    }

    /// Clic droit sur un PC : son terminal s'ouvre pour ce joueur.
    pub fn open_terminal(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
        let opened = open_menu(host, click)?;
        if opened {
            let pos = Pos::new(click.pos[0], click.pos[1], click.pos[2]);
            self.with_level(host.dimension(), |level| level.sessions.open(click.player, pos));
        }
        Some(if opened { InteractionResult::Success } else { InteractionResult::Fail })
    }

    /// Clic droit sur une baie : son écran s'ouvre.
    pub fn open_rack(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
        let opened = open_menu(host, click)?;
        Some(if opened { InteractionResult::Success } else { InteractionResult::Fail })
    }

    /// L'état d'une baie pour son écran (données du menu), s'il a changé.
    pub fn rack_data(&self, dimension: &str, pos: [i32; 3], current: &[i32]) -> Option<Vec<i32>> {
        self.with_level(dimension, |level| {
            let id = level.engine.device_at(Pos::new(pos[0], pos[1], pos[2]))?;
            let data = rack::data(level.engine.device(id)?, level.engine.balance());
            (data != current).then_some(data)
        })
        .flatten()
    }

    /// Un clic sur une case de baie : la pile portée y entre si elle convient (un serveur dans un
    /// emplacement libre, un support à une place libre d'un serveur), sinon, main vide, ce qui y
    /// est sort dans la main avec son contenu.
    pub fn rack_action(
        &self,
        host: &mut dyn ServerHost,
        pos: [i32; 3],
        action: RackAction,
        carried: &mut Option<ItemStack>,
    ) {
        let dimension = host.dimension();
        let pos = Pos::new(pos[0], pos[1], pos[2]);
        match carried.take() {
            Some(stack) => {
                let placed = self.place_in_rack(host, dimension, pos, Some(action), &stack);
                if !placed {
                    *carried = Some(stack);
                }
            }
            None => {
                let taken = self
                    .with_level(dimension, |level| {
                        let id = level.engine.device_at(pos)?;
                        let drop = match action {
                            RackAction::Server(index) => {
                                let (kind, media) = level.engine.take_server(id, index)?;
                                Drop::Server(kind, media)
                            }
                            RackAction::Medium(index) => Drop::Medium(level.engine.take_medium(id, index)?),
                        };
                        level.mark_dirty();
                        Some((DropRecord::of(&drop, &level.items), drop))
                    })
                    .flatten();
                let Some((record, drop)) = taken else { return };
                match items::drop_stack(host_ref(host), &record) {
                    Some(stack) => *carried = Some(stack),
                    // Pas d'objet pour le porter : il retourne à sa place.
                    None => self.with_level(dimension, |level| {
                        if let Some(id) = level.engine.device_at(pos) {
                            let back = match (action, drop) {
                                (RackAction::Server(index), Drop::Server(kind, media)) => {
                                    level.engine.insert_server(id, index, kind, media).is_ok()
                                }
                                (RackAction::Medium(index), Drop::Medium(medium)) => {
                                    level.engine.insert_medium(id, index, medium).is_ok()
                                }
                                _ => false,
                            };
                            debug_assert!(back, "la place vient de se libérer");
                        }
                    }).unwrap_or(()),
                }
            }
        }
    }

    /// Range une pile (un serveur, ou un support) dans la baie : à la place visée, ou à la
    /// première place libre qui convient. Vrai si elle est entrée (la pile est alors consommée).
    pub fn place_in_rack(
        &self,
        host: &mut dyn ServerHost,
        dimension: &str,
        pos: Pos,
        target: Option<RackAction>,
        stack: &ItemStack,
    ) -> bool {
        if stack.count() != 1 {
            return false;
        }
        let host_view = host_ref(host);
        if let Some(kind) = items::server_kind(host_view, stack) {
            let records = items::server_media(stack);
            return self
                .with_level(dimension, |level| {
                    let id = level.engine.device_at(pos)?;
                    let servers = level.engine.device(id)?.servers().to_vec();
                    let index = match target {
                        Some(RackAction::Server(index)) => index,
                        Some(RackAction::Medium(_)) => return None,
                        None => servers.iter().position(Option::is_none)?,
                    };
                    let media = records.into_iter().map(|record| record.map(|record| record.restore(host_view, &mut level.items))).collect();
                    level.engine.insert_server(id, index, kind, media).ok()?;
                    level.mark_dirty();
                    Some(())
                })
                .flatten()
                .is_some();
        }
        let Some((family, tier)) = items::medium_kind(host_view, stack) else { return false };
        let record = MediumRecord { family, tier, contents: items::medium_contents(stack) };
        self.with_level(dimension, |level| {
            let id = level.engine.device_at(pos)?;
            let device = level.engine.device(id)?;
            let index = match target {
                Some(RackAction::Medium(index)) => index,
                Some(RackAction::Server(_)) => return None,
                None => (0..device.slots().len()).find(|&index| device.slot_usable(index) && device.slots()[index].is_none())?,
            };
            let medium = record.restore(host_view, &mut level.items);
            level.engine.insert_medium(id, index, medium).ok()?;
            level.mark_dirty();
            Some(())
        })
        .flatten()
        .is_some()
    }

    /// Le joueur a fermé un menu : s'il regardait un terminal, sa session s'arrête.
    pub fn close_terminal(&self, player: u128) {
        for level in self.levels.lock().expect("niveaux").values_mut() {
            level.sessions.close(player);
        }
    }

    /// Fait entrer une pile dans le réseau par le PC en `pos`, à sa cadence. Renvoie ce qui n'est
    /// pas entré.
    pub fn deposit(&self, host: &mut dyn ServerHost, pos: [i32; 3], mut stack: ItemStack) -> Option<ItemStack> {
        let dimension = host.dimension();
        let pos = Pos::new(pos[0], pos[1], pos[2]);
        let count = stack.count();
        let resource = ItemResource::of(&stack);
        let identity = items::identity(host_ref(host), &resource);
        let accepted = identity
            .and_then(|identity| {
                self.with_level(dimension, |level| {
                    let id = level.engine.device_at(pos)?;
                    let key = level.items.key(identity, Some(resource));
                    let accepted = level.engine.put_now(id, key, u128::from(count));
                    if accepted > 0 {
                        level.mark_dirty();
                    }
                    Some(accepted)
                })
            })
            .flatten()
            .unwrap_or(0);
        let left = count - u32::try_from(accepted).expect("au plus la pile");
        if left == 0 {
            return None;
        }
        let _ = stack.set_count(left);
        Some(stack)
    }

    /// Un clic dans la grille du terminal (spec 10). Avec une pile portée par la souris, quel que
    /// soit le clic, la pile entre dans le réseau ; sinon, le clic prend des objets du type visé.
    /// Retraits et dépôts sont immédiats, à la cadence du PC (une pile d'avance).
    pub fn terminal_action(
        &self,
        host: &mut dyn ServerHost,
        player: u128,
        pos: [i32; 3],
        action: Action,
        carried: &mut Option<ItemStack>,
    ) {
        if let Some(stack) = carried.take() {
            *carried = self.deposit(host, pos, stack);
            return;
        }
        let dimension = host.dimension();
        let pos = Pos::new(pos[0], pos[1], pos[2]);
        let (key, half) = match action {
            Action::Deposit => return,
            Action::TakeStack(key) | Action::TakeToInventory(key) => (ResourceKey(key), false),
            Action::TakeHalf(key) => (ResourceKey(key), true),
        };
        let Some(resource) = self.with_level(dimension, |level| level.items.resource(key).cloned()).flatten() else {
            return;
        };
        let max = host.max_stack_size(resource.as_stack().item()).unwrap_or(64).max(1);
        // La pile se prépare avant de prendre quoi que ce soit : rien ne sort sans place où aller.
        let Some(mut stack) = resource.to_stack(max) else { return };
        let taken = self
            .with_level(dimension, |level| {
                let id = level.engine.device_at(pos)?;
                let want = if half {
                    (level.engine.network_amount(id, key).min(u128::from(max)) + 1) / 2
                } else {
                    u128::from(max)
                };
                let taken = level.engine.take_now(id, key, want);
                level.mark_dirty();
                Some(taken)
            })
            .flatten()
            .unwrap_or(0);
        let Ok(taken) = u32::try_from(taken) else { return };
        if taken == 0 || stack.set_count(taken).is_err() {
            return;
        }
        if let Action::TakeToInventory(_) = action {
            let given = host.player(player).is_some_and(|target| target.give_stack(host, stack.clone()).is_ok());
            if !given {
                // Le joueur ne peut rien recevoir : la pile retourne dans le réseau, et ce que le
                // réseau ne reprend pas tombe devant le PC. Rien ne se perd.
                let back = self
                    .with_level(dimension, |level| {
                        let id = level.engine.device_at(pos)?;
                        Some(level.engine.put_back(id, key, u128::from(taken)))
                    })
                    .flatten()
                    .unwrap_or(0);
                let left = taken - u32::try_from(back).expect("au plus la pile");
                if left > 0 && stack.set_count(left).is_ok() {
                    let (x, y, z) = (f64::from(pos.x) + 0.5, f64::from(pos.y) + 1.2, f64::from(pos.z) + 0.5);
                    if let Some(level) = host.level(dimension) {
                        let _ = level.spawn_item(host, x, y, z, stack, 10);
                    }
                }
            }
        } else {
            *carried = Some(stack);
        }
    }

    /// Clic droit main vide sur un lecteur : le dernier support occupé revient au joueur.
    pub fn eject_medium(&self, host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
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
        self.give_back(host, click.player, dimension, Drop::Medium(medium));
        Some(InteractionResult::Success)
    }

    /// Donne un support au joueur ; s'il ne peut pas le recevoir, le support tombe au sol plus
    /// tard avec les autres supports en attente.
    fn give_back(&self, host: &mut dyn ServerHost, uuid: u128, dimension: &str, drop: Drop) {
        let record = self.with_level(dimension, |level| DropRecord::of(&drop, &level.items));
        let given = record
            .as_ref()
            .and_then(|record| items::drop_stack(host_ref(host), record))
            .zip(host.player(uuid))
            .is_some_and(|(stack, player)| player.give_stack(host, stack).is_ok());
        if !given {
            let pos = host
                .player(uuid)
                .and_then(|player| player.entity().block_position(host_ref(host)))
                .map_or(Pos::new(0, 0, 0), |[x, y, z]| Pos::new(x, y, z));
            self.with_level(dimension, |level| {
                level.drops.push((pos, drop));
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

/// Ouvre le menu du bloc cliqué pour ce joueur. `None` si rien ne peut s'ouvrir.
fn open_menu(host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<bool> {
    let player = host.player(click.player)?;
    let level = host.level(host.dimension())?;
    let entity = host.block_entity(level, click.pos)?;
    Some(matches!(player.open_menu(host, entity), Ok(true)))
}
