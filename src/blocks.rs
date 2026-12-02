//! Les blocs de Nexus : câbles cuivre, lecteur de bureau et PC de bureau.

use std::sync::Arc;

use mod_api::{
    BlockEntityPart, BlockEntityTickEvent, BlockEntityTickReply, BlockEntityTicksEvent, BlockPart,
    ClientHost, Host, InteractionResult, LevelSide, ModContainer, ModEnergyBuffer,
    MenuButtonEvent, OnBlockStateChangeEvent, Registrar, Screen, ScreenClickEvent, ScreenDrawEvent,
    ScreenEvent, ScreenTooltipEvent, ServerHost,
    SettingSpec, Tag, UseItemOnEvent, UseWithoutItemEvent,
};
use nexus_engine::Pos;

use crate::terminal::{self, Action, Hit, Layout, View};
use crate::terminal_client::{full_count, TerminalClient};
use crate::world::{Element, World};

pub const DRIVE: &str = "nexus:desktop_drive";
pub const PC: &str = "nexus:desktop_pc";
pub const CABLES: [&str; 3] = ["nexus:copper_cable_1", "nexus:copper_cable_2", "nexus:copper_cable_3"];

pub fn register(r: &mut dyn Registrar, world: &Arc<World>, client: &Arc<TerminalClient>) {
    let drive_type = r.block_entity_type("desktop_drive").blocks(&["desktop_drive"]).build();
    r.block_entity_part(&drive_type, DrivePart { world: world.clone() })
        .expect("type de block entity du lecteur");
    let drive = r.block_key(DRIVE);
    // Le tampon du jeu reçoit l'énergie des autres mods ; chaque tick, le lecteur la verse dans
    // la réserve de son réseau.
    r.block_energy(&drive, energy_buffer());
    let pc_type = r.block_entity_type("desktop_pc").blocks(&["desktop_pc"]).build();
    r.block_entity_part(&pc_type, PcPart { world: world.clone(), client: client.clone() })
        .expect("type de block entity du PC");
    let pc = r.block_key(PC);
    r.block_energy(&pc, energy_buffer());
    r.block_container(
        &pc,
        ModContainer {
            slots: 1,
            faces: Default::default(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            menu: Some(terminal::MENU.to_owned()),
        },
    );
    for (key, label) in [
        (terminal::COLUMNS_SETTING, "nexus.setting.terminal_columns"),
        (terminal::ROWS_SETTING, "nexus.setting.terminal_rows"),
    ] {
        let (min, max, default) = if key == terminal::COLUMNS_SETTING { (9.0, 18.0, 9.0) } else { (3.0, 12.0, 6.0) };
        if let Err(error) = r.register_setting(SettingSpec::range(key, label, min, max, 1.0, default)) {
            eprintln!("[nexus] réglage {key} refusé : {error:?}");
        }
    }
    for cable in CABLES {
        let key = r.block_key(cable);
        r.block_part(key, CablePart { world: world.clone() });
    }
}

/// Le tampon du jeu reçoit l'énergie des autres mods ; chaque tick, l'appareil la verse dans la
/// réserve de son réseau (spec 2).
fn energy_buffer() -> ModEnergyBuffer {
    ModEnergyBuffer {
        capacity: 1_000,
        max_insert: 1_000,
        max_extract: 0,
        insert_faces: [true; 6],
        extract_faces: [false; 6],
    }
}

/// Verse dans le réseau l'énergie que le tampon du bloc a reçue. Vrai si le bloc a changé.
fn feed_from_buffer(world: &World, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) -> bool {
    let stored = match event.entity.nbt.get(&"energy".into()) {
        Some(Tag::Int(energy)) => u64::try_from(*energy).unwrap_or(0),
        _ => 0,
    };
    let [x, y, z] = event.pos;
    let accepted = if stored == 0 { 0 } else { world.feed_energy(host.dimension(), Pos::new(x, y, z), stored) };
    if accepted == 0 {
        return false;
    }
    let left = i32::try_from(stored - accepted).unwrap_or(i32::MAX);
    event.entity.nbt.insert("energy".into(), Tag::Int(left));
    true
}

/// Note la pose et le retrait d'un bloc de Nexus ; le moteur s'en charge au tick du niveau.
fn notice(world: &World, level: LevelSide<'_>, event: &OnBlockStateChangeEvent) {
    let LevelSide::Server(level) = level else { return };
    let old = level.state_block(event.old).and_then(Element::of_block);
    let new = level.state_block(event.new).and_then(Element::of_block);
    let pos = Pos::new(event.pos.x, event.pos.y, event.pos.z);
    world.block_changed(event.dimension.key().id(), pos, old, new);
}

pub struct CablePart {
    world: Arc<World>,
}

#[mod_api::horizon_part]
impl BlockPart for CablePart {
    fn on_block_state_change(&self, level: LevelSide, event: &mut OnBlockStateChangeEvent) {
        notice(&self.world, level, event);
    }
}

pub struct DrivePart {
    world: Arc<World>,
}

#[mod_api::horizon_part]
impl BlockPart for DrivePart {
    fn on_block_state_change(&self, level: LevelSide, event: &mut OnBlockStateChangeEvent) {
        notice(&self.world, level, event);
    }

    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        self.world.insert_floppy(host, event.click)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        self.world.eject_floppy(host, event.click)
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for DrivePart {
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        if !feed_from_buffer(&self.world, host, event) {
            *event.reply = BlockEntityTickReply::Unchanged;
        }
    }
}

/// Le PC de bureau : il ouvre son terminal au clic droit, avec ou sans objet en main.
pub struct PcPart {
    world: Arc<World>,
    client: Arc<TerminalClient>,
}

#[mod_api::horizon_part]
impl BlockPart for PcPart {
    fn on_block_state_change(&self, level: LevelSide, event: &mut OnBlockStateChangeEvent) {
        notice(&self.world, level, event);
    }

    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        self.world.open_terminal(host, event.click)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        self.world.open_terminal(host, event.click)
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for PcPart {
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// L'énergie, puis la case de dépôt : ce qui y est posé entre dans le réseau, à la cadence
    /// du PC ; ce qui ne rentre pas y reste, visible et reprenable.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let fed = feed_from_buffer(&self.world, host, event);
        let waiting = event.entity.items.first().cloned().flatten();
        let mut drained = false;
        if let Some(stack) = waiting {
            let count = stack.count();
            let left = self.world.deposit(host, event.pos, stack);
            if left.as_ref().map_or(0, |stack| stack.count()) != count {
                event.entity.items[0] = left;
                drained = true;
            }
        }
        if !fed && !drained {
            *event.reply = BlockEntityTickReply::Unchanged;
        }
    }

    fn screen(&self, host: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Layout::of(host).screen())
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let layout = Layout::of(host);
        let (cells, scroll, max_scroll) = self.client.cells(layout.columns, layout.rows);
        let (search, focused) = self.client.search();
        let view = View { search: &search, focused, sort: self.client.sort(), cells: &cells, scroll, max_scroll };
        terminal::draw(layout, event.draw, event.origin, &view);
    }

    /// Un clic hors des emplacements : la recherche, le tri, la barre de défilement, ou une case
    /// de la grille (qui devient un bouton du menu pour le serveur).
    fn screen_click(&self, host: &dyn ClientHost, event: &mut ScreenClickEvent<'_>) -> Option<i32> {
        let layout = Layout::of(host);
        let hit = layout.hit(event.at);
        self.client.focus(hit == Hit::Search);
        match hit {
            Hit::Search | Hit::Nothing => None,
            Hit::Sort => {
                self.client.next_sort();
                None
            }
            Hit::Scrollbar(ratio) => {
                let (_, _, max_scroll) = self.client.cells(layout.columns, layout.rows);
                self.client.scroll_to((ratio * max_scroll as f32).round() as u32);
                None
            }
            Hit::Cell(index) => {
                let (cells, ..) = self.client.cells(layout.columns, layout.rows);
                let action = match cells.get(index as usize) {
                    None => Action::Deposit,
                    Some(cell) if host.modifiers().shift() => Action::TakeToInventory(cell.key),
                    Some(cell) if event.right => Action::TakeHalf(cell.key),
                    Some(cell) => Action::TakeStack(cell.key),
                };
                action.id()
            }
        }
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        let layout = Layout::of(host);
        let Hit::Cell(index) = layout.hit(event.at) else { return };
        let (cells, ..) = self.client.cells(layout.columns, layout.rows);
        if let Some(cell) = cells.get(index as usize) {
            event.lines.push(cell.name.clone());
            event.lines.push(format!("× {}", full_count(cell.count)));
        }
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        let Some(action) = Action::from_id(event.context.id) else { return };
        self.world.terminal_action(host, event.context.player, event.context.pos, action, event.carried);
    }
}
