//! Les blocs de Nexus : câbles cuivre, lecteur de bureau, PC de bureau, baies et ports.

use std::sync::Arc;

use mod_api::{
    BlockEntityPart, BlockEntityTickEvent, BlockEntityTickReply, BlockEntityTicksEvent, BlockPart, BlockSignalEvent,
    BlockState, IsSignalSourceEvent,
    ClientHost, Host, InteractionResult, ItemPart, ItemStack, LevelHost, LevelSide, ModContainer, ModEnergyBuffer,
    StateForPlacementEvent, Text, TooltipEvent,
    MenuButtonEvent, MenuContainer, MenuPart, MenuSlotRulesEvent, OnBlockStateChangeEvent, Registrar, Screen, ScreenClickEvent, ScreenDrawEvent,
    ScreenEvent, ScreenTooltipEvent, ServerHost,
    SettingSpec, Tag, UseItemOnEvent, UseWithoutItemEvent,
};
use nexus_engine::Pos;

use crate::items;
use crate::exchanger;
use crate::fabricator;
use crate::crafting;
use crate::programs;
use crate::scheduler::{self, SchedulerClient};
use crate::terminal_client;
use crate::port::{self, PortAction, PortClient};
use crate::rack::{self, RackAction};
use crate::terminal::{self, Action, Hit, Layout, View};
use crate::terminal_client::{full_count, TerminalClient};
use crate::world::{side_name, Element, World};

pub const DRIVE: &str = "nexus:desktop_drive";
pub const PC: &str = "nexus:desktop_pc";
pub const CABLES: [&str; 3] = ["nexus:copper_cable_1", "nexus:copper_cable_2", "nexus:copper_cable_3"];
/// Débogage : un onduleur à la réserve sans fond.
pub const CREATIVE_UPS: &str = "nexus:creative_ups";
pub const FIBERS: [&str; 2] = ["nexus:fiber_1", "nexus:fiber_2"];
pub const SWITCHES: [&str; 3] = ["switch_1", "switch_2", "switch_3"];
pub const BUNDLE: &str = "nexus:bundle";

/// Les fabricateurs, niveaux 1 à 3.
pub const FABRICATORS: [&str; 3] = ["fabricator_1", "fabricator_2", "fabricator_3"];

/// Les ports d'entrée puis de sortie, niveaux 1 à 3.
pub const PORTS: [&str; 6] = [
    "import_port_1",
    "import_port_2",
    "import_port_3",
    "export_port_1",
    "export_port_2",
    "export_port_3",
];

/// Les blocs qu'un clic droit actionne : lecteur, PC, baies et ports. Comme un coffre, ils
/// n'utilisent pas l'objet en main, sauf accroupi (voir `right_click_block` dans `lib.rs`).
pub fn acts_on_click(id: &str) -> bool {
    id == DRIVE
        || id == PC
        || id == "nexus:rack"
        || id == "nexus:large_rack"
        || id == AUTOMATE
        || id == scheduler::BLOCK
        || id == exchanger::BLOCK
        || id.strip_prefix("nexus:").is_some_and(|name| PORTS.contains(&name) || FABRICATORS.contains(&name))
}

pub const AUTOMATE: &str = "nexus:automate";

pub fn register(
    r: &mut dyn Registrar,
    world: &Arc<World>,
    client: &Arc<TerminalClient>,
    port_client: &Arc<PortClient>,
    scheduler_client: &Arc<SchedulerClient>,
) {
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
    let rack_type = r.block_entity_type("rack").blocks(&["rack", "large_rack"]).build();
    r.block_entity_part(&rack_type, RackPart { world: world.clone() })
        .expect("type de block entity de la baie");
    r.menu_part(rack::MENU, RackSlot);
    for id in [rack::RACK, rack::LARGE_RACK] {
        let block = r.block_key(id);
        r.block_energy(&block, energy_buffer());
        r.block_container(
            &block,
            ModContainer {
                slots: 1,
                faces: Default::default(),
                inputs: Vec::new(),
                outputs: Vec::new(),
                menu: Some(rack::MENU.to_owned()),
            },
        );
    }
    let port_type = r.block_entity_type("port").blocks(&PORTS).build();
    r.block_entity_part(&port_type, PortPart { world: world.clone(), client: port_client.clone() })
        .expect("type de block entity des ports");
    r.menu_part(port::MENU, PortSlot);
    for name in PORTS {
        let block = r.block_key(&format!("nexus:{name}"));
        r.block_container(
            &block,
            ModContainer {
                slots: 1,
                faces: Default::default(),
                inputs: Vec::new(),
                outputs: Vec::new(),
                menu: Some(port::MENU.to_owned()),
            },
        );
    }
    let fabricator_type = r.block_entity_type("fabricator").blocks(&FABRICATORS).build();
    r.block_entity_part(&fabricator_type, FabricatorPart { world: world.clone() })
        .expect("type de block entity des fabricateurs");
    r.menu_part(fabricator::MENU, KeySlot);
    for name in FABRICATORS {
        let block = r.block_key(&format!("nexus:{name}"));
        r.block_container(
            &block,
            ModContainer {
                slots: nexus_engine::FABRICATOR_PROGRAMS,
                faces: Default::default(),
                inputs: Vec::new(),
                outputs: Vec::new(),
                menu: Some(fabricator::MENU.to_owned()),
            },
        );
    }
    let automate_type = r.block_entity_type("automate").blocks(&["automate"]).build();
    r.block_entity_part(&automate_type, AutomatePart { world: world.clone() }).expect("type de block entity de l'automate");
    r.menu_part(fabricator::AUTOMATE_MENU, ProcessingKeySlot);
    let automate = r.block_key(AUTOMATE);
    r.block_container(
        &automate,
        ModContainer {
            slots: nexus_engine::FABRICATOR_PROGRAMS,
            faces: Default::default(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            menu: Some(fabricator::AUTOMATE_MENU.to_owned()),
        },
    );
    let exchanger_type = r.block_entity_type("exchanger").blocks(&["exchanger"]).build();
    r.block_entity_part(&exchanger_type, ExchangerPart { world: world.clone() }).expect("type de block entity de l'échangeur");
    r.menu_part(exchanger::MENU, CoolerSlot);
    let exchanger_block = r.block_key(exchanger::BLOCK);
    r.block_container(
        &exchanger_block,
        ModContainer {
            slots: nexus_engine::EXCHANGER_MODULES,
            faces: Default::default(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            menu: Some(exchanger::MENU.to_owned()),
        },
    );
    let scheduler_type = r.block_entity_type("scheduler").blocks(&["scheduler"]).build();
    r.block_entity_part(&scheduler_type, SchedulerPart { world: world.clone(), client: scheduler_client.clone() })
        .expect("type de block entity du planificateur");
    r.menu_part(scheduler::MENU, PortSlot);
    let scheduler_block = r.block_key(scheduler::BLOCK);
    r.block_container(
        &scheduler_block,
        ModContainer { slots: 1, faces: Default::default(), inputs: Vec::new(), outputs: Vec::new(), menu: Some(scheduler::MENU.to_owned()) },
    );
    let usb_key = r.item_key("nexus:usb_key");
    r.item_part(usb_key, KeyTooltip);
    // L'onduleur reçoit l'énergie des autres mods par un tampon plus large que les autres
    // appareils, et la verse dans sa réserve à chaque tick.
    let ups_type = r.block_entity_type("ups").blocks(&["ups_1", "ups_2"]).build();
    r.block_entity_part(&ups_type, SwitchPart { world: world.clone() }).expect("type de block entity des onduleurs");
    for name in ["nexus:ups_1", "nexus:ups_2"] {
        let block = r.block_key(name);
        r.block_energy(&block, ModEnergyBuffer { capacity: 10_000, max_insert: 10_000, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6] });
    }
    let switch_type = r.block_entity_type("switch").blocks(&SWITCHES).build();
    r.block_entity_part(&switch_type, SwitchPart { world: world.clone() }).expect("type de block entity des switchs");
    for name in SWITCHES {
        let block = r.block_key(&format!("nexus:{name}"));
        r.block_energy(&block, energy_buffer());
    }
    let bundle = r.block_key(BUNDLE);
    r.block_part(bundle, BundlePart { world: world.clone() });
    for id in CABLES.into_iter().chain(FIBERS).chain([CREATIVE_UPS]) {
        let key = r.block_key(id);
        r.block_part(key, PassivePart { world: world.clone() });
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
    let new = level.state_block(event.new).and_then(Element::of_block).map(|new| new.oriented(|key| level.state_property(event.new, key)));
    let pos = Pos::new(event.pos.x, event.pos.y, event.pos.z);
    world.block_changed(event.dimension.key().id(), pos, old, new);
}

/// Un bloc sans écran ni tampon d'énergie : les câbles cuivre, la fibre et l'onduleur créatif.
pub struct PassivePart {
    world: Arc<World>,
}

#[mod_api::horizon_part]
impl BlockPart for PassivePart {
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
        self.world.insert_medium(host, event.click)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        self.world.eject_medium(host, event.click)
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
        let draft = self.client.draft();
        let craft = self.client.craft();
        let status = self.client.status();
        let tr = |key: &str, fallback: &str| host.translate(key).unwrap_or_else(|| fallback.to_owned());
        let notice = programs::Notice::text(draft.notice).map(|(key, fallback)| tr(key, fallback)).unwrap_or_default();
        let kinds = [tr("nexus.craft.from_stock", "stock"), tr("nexus.craft.made", "fabriqué"), tr("nexus.craft.lacking", "manque")];
        let plan_lines = craft
            .lines
            .iter()
            .map(|(stack, amount, kind)| {
                let label = kinds.get(usize::from(*kind)).cloned().unwrap_or_default();
                (format!("{} × {} ({label})", full_count(*amount), host.hover_name(stack)), *kind)
            })
            .collect();
        let mut plan = crafting::plan_text(craft.status).map(|(key, fallback)| tr(key, fallback)).unwrap_or_default();
        if craft.status == crafting::plan_state::READY {
            plan = format!("{plan} ({} Mo)", full_count(craft.ram));
        }
        let orders = status
            .orders
            .iter()
            .map(|(id, stack, amount, state, remaining)| {
                let (key, fallback) = crafting::order_text(*state);
                format!("n°{id} : {} × {} — {}, {remaining}", full_count(*amount), host.hover_name(stack), tr(key, fallback))
            })
            .collect();
        let labels = terminal::Labels {
            inventory: tr("container.inventory", "Inventaire"),
            write: tr("nexus.terminal.write", "Écrire"),
            clear: tr("nexus.terminal.clear", "Vider"),
            mode: if draft.processing { tr("nexus.program.machine", "Machine") } else { tr("nexus.program.crafting", "Établi") },
            chance: format!("{} %", draft.chance),
            notice,
            compute: tr("nexus.craft.compute", "Calculer"),
            launch: tr("nexus.craft.launch", "Lancer"),
            plan,
            pick: tr("nexus.craft.pick", "Choisis un objet « + » dans le stock"),
            plan_lines,
            energy: format!("{} : {} FE", tr("nexus.status.energy", "Énergie"), full_count(status.energy)),
            orders,
        };
        let icon = |id: &str| mod_api::Identifier::parse(id).ok().and_then(|id| host.item_key(&id)).and_then(|key| ItemStack::new(key, 1));
        let tab_icons = [icon("minecraft:chest"), icon("minecraft:crafting_table"), icon("nexus:usb_key"), icon("minecraft:comparator")];
        let view = View {
            tab: self.client.tab(),
            tab_icons: &tab_icons,
            labels: &labels,
            search: &search,
            focused,
            sort: self.client.sort(),
            cells: &cells,
            scroll,
            max_scroll,
            draft: &draft,
            filter: self.client.filter(),
            craft: &craft,
            status: &status,
        };
        terminal::draw(layout, event.draw, event.origin, &view);
    }

    /// Un clic hors des emplacements : un onglet, puis ce que montre l'onglet ouvert. Ce qui
    /// touche au serveur devient un bouton du menu. Dans le stock, un objet qu'on ne fait que
    /// fabriquer (ou Ctrl + clic sur un objet fabricable) ouvre l'onglet craft.
    fn screen_click(&self, host: &dyn ClientHost, event: &mut ScreenClickEvent<'_>) -> Option<i32> {
        let layout = Layout::of(host);
        let hit = layout.hit(event.at, self.client.tab());
        self.client.focus(hit == Hit::Search);
        match hit {
            Hit::Search | Hit::Nothing | Hit::PlanLine(_) | Hit::Order(_) => None,
            // Les résultats ne se règlent qu'en mode machine ; un clic droit ajoute 16.
            Hit::Result(index) if self.client.draft().processing => Action::DraftCell(9 + index + if event.right { 16 } else { 0 }).id(),
            Hit::Result(_) => None,
            Hit::Mode => Action::ToggleMode.id(),
            Hit::Chance if self.client.draft().processing => Action::NextChance.id(),
            Hit::Chance => None,
            Hit::ContinueOrder(index) => {
                let order = self.client.status().orders.get(index).map(|(id, ..)| *id)?;
                Action::ContinueOrder(u32::try_from(order).ok()?).id()
            }
            Hit::Tab(tab) => {
                self.client.set_tab(tab);
                None
            }
            Hit::Filter => {
                self.client.next_filter();
                None
            }
            Hit::DraftCell(index) => Action::DraftCell(index + if event.right { 16 } else { 0 }).id(),
            Hit::Write => Action::Write.id(),
            Hit::ClearDraft => Action::ClearDraft.id(),
            Hit::Amount(delta) => {
                self.client.add_amount(delta);
                None
            }
            Hit::Compute => {
                let amount = self.client.craft().amount;
                Action::Compute(u32::try_from(amount).unwrap_or(u32::MAX)).id()
            }
            Hit::Launch => Action::Launch.id(),
            Hit::CancelOrder(index) => {
                let order = self.client.status().orders.get(index).map(|(id, ..)| *id)?;
                Action::CancelOrder(u32::try_from(order).ok()?).id()
            }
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
                    Some(cell) if cell.craftable && (cell.count == 0 || host.modifiers().control()) => {
                        self.client.select(cell.key);
                        Action::Select(cell.key)
                    }
                    Some(cell) if cell.count == 0 => return None,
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
        let tr = |key: &str, fallback: &str| host.translate(key).unwrap_or_else(|| fallback.to_owned());
        match layout.hit(event.at, self.client.tab()) {
            Hit::Cell(index) => {
                let (cells, ..) = self.client.cells(layout.columns, layout.rows);
                if let Some(cell) = cells.get(index as usize) {
                    event.lines.push(cell.name.clone());
                    event.lines.push(format!("× {}", full_count(cell.count)));
                    if cell.craftable {
                        event.lines.push(tr("nexus.craft.craftable", "Fabricable : clic (Ctrl + clic s'il y en a)"));
                    }
                }
            }
            Hit::Tab(tab) => event.lines.push(match tab {
                terminal_client::Tab::Stock => tr("nexus.terminal.tab.stock", "Stock"),
                terminal_client::Tab::Craft => tr("nexus.terminal.tab.craft", "Craft"),
                terminal_client::Tab::Programs => tr("nexus.terminal.tab.programs", "Programmes"),
                terminal_client::Tab::Status => tr("nexus.terminal.tab.status", "État"),
            }),
            Hit::Filter => event.lines.push(match self.client.filter() {
                terminal_client::Filter::All => tr("nexus.terminal.filter.all", "Tout : en stock et fabricable"),
                terminal_client::Filter::InStock => tr("nexus.terminal.filter.stock", "En stock"),
                terminal_client::Filter::Craftable => tr("nexus.terminal.filter.craftable", "Fabricable"),
            }),
            Hit::DraftCell(index) => {
                if let Some(stack) = self.client.draft().grid.get(index as usize).cloned().flatten() {
                    event.lines.push(host.hover_name(&stack));
                } else {
                    event.lines.push(tr("nexus.program.cell", "Clic avec un objet : le copier ici"));
                }
            }
            Hit::Result(index) => {
                let draft = self.client.draft();
                match draft.outputs.get(index as usize).cloned().flatten() {
                    Some(stack) => event.lines.push(format!("{} × {}", stack.count(), host.hover_name(&stack))),
                    None if draft.processing => event.lines.push(tr("nexus.program.output", "Clic avec un objet : un résultat")),
                    None => {}
                }
            }
            Hit::Mode => event.lines.push(tr("nexus.program.mode_help", "Établi : une recette pour un fabricateur. Machine : un traitement pour un automate")),
            Hit::Chance => event.lines.push(tr("nexus.program.chance_help", "La chance qu'un essai donne ses résultats")),
            Hit::ContinueOrder(_) => event.lines.push(tr("nexus.order.continue", "Continuer : autant d'essais que prévu au départ")),
            Hit::Write => event.lines.push(tr("nexus.program.write_help", "Écrit la recette sur une clé vierge de l'inventaire")),
            Hit::CancelOrder(_) => event.lines.push(tr("nexus.order.cancel", "Annuler : tout revient au stock")),
            Hit::Order(index) => {
                if let Some((id, stack, amount, state, remaining)) = self.client.status().orders.get(index) {
                    let (key, fallback) = crafting::order_text(*state);
                    event.lines.push(format!("n°{id} : {} × {}", full_count(*amount), host.hover_name(stack)));
                    event.lines.push(tr(key, fallback));
                    event.lines.push(format!("{} : {remaining}", tr("nexus.order.remaining", "Crafts restants")));
                }
            }
            _ => {}
        }
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        let Some(action) = Action::from_id(event.context.id) else { return };
        self.world.terminal_action(host, event.context.player, event.context.pos, action, event.carried);
    }
}

/// La baie (et la grande baie) : ses serveurs et leurs supports, dans un écran.
pub struct RackPart {
    world: Arc<World>,
}

#[mod_api::horizon_part]
impl BlockPart for RackPart {
    fn on_block_state_change(&self, level: LevelSide, event: &mut OnBlockStateChangeEvent) {
        notice(&self.world, level, event);
    }

    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        self.world.open_rack(host, event.click)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        self.world.open_rack(host, event.click)
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for RackPart {
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// L'énergie, la case d'insertion (ce qui y est posé va à la première place libre qui
    /// convient), puis l'état publié pour l'écran.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let mut changed = feed_from_buffer(&self.world, host, event);
        let dimension = host.dimension();
        if let Some(stack) = event.entity.items.first().cloned().flatten() {
            let [x, y, z] = event.pos;
            if self.world.place_in_rack(host, dimension, Pos::new(x, y, z), None, &stack) {
                event.entity.items[0] = None;
                changed = true;
            }
        }
        if let Some(data) = self.world.rack_data(dimension, event.pos, &event.entity.data) {
            event.entity.data = data;
            changed = true;
        }
        if !changed {
            *event.reply = BlockEntityTickReply::Unchanged;
        }
    }

    fn screen(&self, _: &dyn Host, event: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(rack::Layout::of(event.block).screen())
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        rack::draw(rack::Layout::of(event.block), host, event.draw, event.origin, event.data);
    }

    fn screen_click(&self, _: &dyn ClientHost, event: &mut ScreenClickEvent<'_>) -> Option<i32> {
        rack::Layout::of(event.block).hit(event.at).map(RackAction::id)
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        let layout = rack::Layout::of(event.block);
        let lines = rack::tooltip(layout, event.data, event.at, |stack| host.hover_name(stack), host);
        event.lines.extend(lines);
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        let Some(action) = RackAction::from_id(event.context.id) else { return };
        self.world.rack_action(host, event.context.pos, action, event.carried);
    }
}

/// La case d'insertion d'une baie ne prend que des serveurs et des supports, un à la fois : le
/// reste n'aurait nulle part où aller. Vaut côté serveur et dans la prédiction du client.
pub struct RackSlot;

#[mod_api::horizon_part]
impl MenuPart for RackSlot {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container != MenuContainer::Main {
            return;
        }
        let fits = items::server_kind(host, event.stack).is_some()
            || items::medium_kind(host, event.stack).is_some()
            || items::part_kind(host, event.stack).is_some();
        event.may_place = fits;
        event.max_stack = 1;
    }
}

/// Les ports : posés contre un inventaire, ils le regardent ; clic droit pour leur écran.
pub struct PortPart {
    world: Arc<World>,
    client: Arc<PortClient>,
}

#[mod_api::horizon_part]
impl BlockPart for PortPart {
    fn on_block_state_change(&self, level: LevelSide, event: &mut OnBlockStateChangeEvent) {
        notice(&self.world, level, event);
    }

    /// Le port regarde le bloc contre lequel on l'a posé.
    fn state_for_placement(&self, level: &dyn LevelHost, event: &mut StateForPlacementEvent<'_>) -> Option<Option<BlockState>> {
        let facing = nexus_engine::Side::ALL[event.context.face.opposite() as usize];
        level.state_with_property(event.state, "facing", side_name(facing)).map(Some)
    }

    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        self.world.open_port(host, event.click)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        self.world.open_port(host, event.click)
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for PortPart {
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// L'état du port, publié pour son écran.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        match self.world.port_data(host.dimension(), event.pos, &event.entity.data) {
            Some(data) => event.entity.data = data,
            None => *event.reply = BlockEntityTickReply::Unchanged,
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(port::screen())
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        port::draw(event.block, host, event.draw, event.origin, event.data, &self.client);
    }

    fn screen_click(&self, _: &dyn ClientHost, event: &mut ScreenClickEvent<'_>) -> Option<i32> {
        port::hit(event.at, event.right).map(PortAction::id)
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        let lines = port::tooltip(event.block, host, event.data, event.at, &self.client);
        event.lines.extend(lines);
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        let Some(action) = PortAction::from_id(event.context.id) else { return };
        self.world.port_action(host, event.context.player, event.context.pos, action, event.carried);
    }
}

/// L'emplacement caché d'un port ne prend rien, pas même par maj + clic.
pub struct PortSlot;

#[mod_api::horizon_part]
impl MenuPart for PortSlot {
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main {
            event.may_place = false;
        }
    }
}

/// Le fabricateur : ses clés USB dans de vrais emplacements, son état dans les données du menu.
pub struct FabricatorPart {
    world: Arc<World>,
}

#[mod_api::horizon_part]
impl BlockPart for FabricatorPart {
    fn on_block_state_change(&self, level: LevelSide, event: &mut OnBlockStateChangeEvent) {
        notice(&self.world, level, event);
    }

    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        self.world.open_fabricator(host, event.click)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        self.world.open_fabricator(host, event.click)
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for FabricatorPart {
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// Les programmes de ses clés, si elles ont changé, puis l'état publié pour l'écran.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let dimension = host.dimension();
        self.world.sync_fabricator(&*host, dimension, event.pos, &event.entity.items);
        match self.world.fabricator_data(dimension, event.pos, &event.entity.data) {
            Some(data) => event.entity.data = data,
            None => *event.reply = BlockEntityTickReply::Unchanged,
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(fabricator::screen())
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        fabricator::draw(host, event.draw, event.origin, event.data);
    }
}

/// L'échangeur (spec 3.3) : quatre modules, recopiés dans le moteur à chaque tick, et la chaleur
/// de sa baie à l'écran.
pub struct ExchangerPart {
    world: Arc<World>,
}

#[mod_api::horizon_part]
impl BlockPart for ExchangerPart {
    fn on_block_state_change(&self, level: LevelSide, event: &mut OnBlockStateChangeEvent) {
        notice(&self.world, level, event);
    }

    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        self.world.open_fabricator(host, event.click)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        self.world.open_fabricator(host, event.click)
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for ExchangerPart {
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let dimension = host.dimension();
        match self.world.sync_exchanger(&*host, dimension, event.pos, &event.entity.items, &event.entity.data) {
            Some(data) => event.entity.data = data,
            None => *event.reply = BlockEntityTickReply::Unchanged,
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(exchanger::screen())
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        exchanger::draw(host, event.draw, event.origin, event.data);
    }
}

/// Les emplacements d'un échangeur ne prennent que des modules, un par emplacement.
pub struct CoolerSlot;

#[mod_api::horizon_part]
impl MenuPart for CoolerSlot {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container != MenuContainer::Main {
            return;
        }
        event.may_place = items::cooler_kind(host, event.stack).is_some();
        event.max_stack = 1;
    }
}

/// Les emplacements d'un fabricateur ne prennent que des clés USB écrites d'une recette
/// d'établi, une par emplacement.
pub struct KeySlot;

#[mod_api::horizon_part]
impl MenuPart for KeySlot {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container != MenuContainer::Main {
            return;
        }
        let craft = items::is_key(host, event.stack)
            && items::key_program(event.stack).is_some_and(|program| program.kind == nexus_engine::ProgramKind::Craft);
        event.may_place = craft;
        event.max_stack = 1;
    }
}

/// L'automate : posé contre une machine, il la regarde (propriété `facing`) ; ses clés dans de
/// vrais emplacements, son état et son mode d'attente dans les données du menu.
pub struct AutomatePart {
    world: Arc<World>,
}

#[mod_api::horizon_part]
impl BlockPart for AutomatePart {
    fn on_block_state_change(&self, level: LevelSide, event: &mut OnBlockStateChangeEvent) {
        notice(&self.world, level, event);
    }

    /// L'automate regarde le bloc contre lequel on l'a posé.
    fn state_for_placement(&self, level: &dyn LevelHost, event: &mut StateForPlacementEvent<'_>) -> Option<Option<BlockState>> {
        let facing = nexus_engine::Side::ALL[event.context.face.opposite() as usize];
        level.state_with_property(event.state, "facing", side_name(facing)).map(Some)
    }

    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        self.world.open_fabricator(host, event.click)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        self.world.open_fabricator(host, event.click)
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for AutomatePart {
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let dimension = host.dimension();
        self.world.sync_fabricator(&*host, dimension, event.pos, &event.entity.items);
        match self.world.fabricator_data(dimension, event.pos, &event.entity.data) {
            Some(data) => event.entity.data = data,
            None => *event.reply = BlockEntityTickReply::Unchanged,
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(fabricator::screen())
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        fabricator::draw_automate(host, event.draw, event.origin, event.data);
    }

    fn screen_click(&self, _: &dyn ClientHost, event: &mut ScreenClickEvent<'_>) -> Option<i32> {
        fabricator::hit_wait(event.at).then_some(1)
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        if fabricator::hit_wait(event.at) {
            event.lines.push(fabricator::wait_tooltip(host));
        }
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        if event.context.id == 1 {
            self.world.toggle_automate_wait(host.dimension(), event.context.pos);
        }
    }
}

/// Le planificateur : ses règles dans un écran ; il lit la redstone autour de lui et en émet
/// (propriété `powered`).
pub struct SchedulerPart {
    world: Arc<World>,
    client: Arc<SchedulerClient>,
}

#[mod_api::horizon_part]
impl BlockPart for SchedulerPart {
    fn on_block_state_change(&self, level: LevelSide, event: &mut OnBlockStateChangeEvent) {
        notice(&self.world, level, event);
    }

    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        self.world.open_scheduler(host, event.click)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        self.world.open_scheduler(host, event.click)
    }

    fn block_signal(&self, level: &dyn LevelHost, event: &mut BlockSignalEvent) {
        if !event.direct && level.state_property(event.state, "powered") == Some("true") {
            event.signal = 15;
        }
    }

    fn is_signal_source(&self, _: &dyn LevelHost, event: &mut IsSignalSourceEvent) {
        event.source = true;
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for SchedulerPart {
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        match self.world.scheduler_tick(host, event.pos, &event.entity.data) {
            Some(data) => event.entity.data = data,
            None => *event.reply = BlockEntityTickReply::Unchanged,
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(scheduler::screen())
    }

    fn screen_draw(&self, _: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        scheduler::draw(&self.client, event.draw, event.origin, event.data);
    }

    fn screen_click(&self, host: &dyn ClientHost, event: &mut ScreenClickEvent<'_>) -> Option<i32> {
        let step = scheduler::step(event.right, host.modifiers().shift(), host.modifiers().control());
        match scheduler::hit(event.at, self.client.page())? {
            scheduler::Hit::Page => {
                self.client.next_page();
                None
            }
            scheduler::Hit::Trigger(rule) => Some(scheduler::Op::CycleTrigger.id(rule)),
            scheduler::Hit::Item(rule) => Some(scheduler::Op::Item.id(rule)),
            scheduler::Hit::Value(rule) => Some(scheduler::Op::Value(step).id(rule)),
            scheduler::Hit::Action(rule) => Some(scheduler::Op::CycleAction.id(rule)),
            scheduler::Hit::Amount(rule) => Some(scheduler::Op::Amount(step).id(rule)),
        }
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut ScreenTooltipEvent<'_>) {
        let tr = |key: &str, fallback: &str| host.translate(key).unwrap_or_else(|| fallback.to_owned());
        let line = match scheduler::hit(event.at, self.client.page()) {
            Some(scheduler::Hit::Trigger(_)) => tr("nexus.scheduler.trigger", "Quand : - éteinte, < sous, > au-dessus, T toutes les N s, R redstone"),
            Some(scheduler::Hit::Item(rule)) => match self.client.rules().get(rule).and_then(|r| r.item.clone()) {
                Some(stack) => host.hover_name(&stack),
                None => tr("nexus.scheduler.item", "Clic avec un objet : l'objet de la règle"),
            },
            Some(scheduler::Hit::Value(_) | scheduler::Hit::Amount(_)) => {
                tr("nexus.scheduler.value", "Gauche +1, droit −1 ; Maj ×64, Ctrl ×1000")
            }
            Some(scheduler::Hit::Action(_)) => tr("nexus.scheduler.action", "Alors : Sig émet un signal redstone, Cmd commande la quantité"),
            Some(scheduler::Hit::Page) | None => return,
        };
        event.lines.push(line);
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        let carried = event.carried.clone();
        self.world.scheduler_action(host, event.context.player, event.context.pos, event.context.id, carried.as_ref());
    }
}

/// Les emplacements d'un automate ne prennent que des clés écrites d'un programme de traitement.
pub struct ProcessingKeySlot;

#[mod_api::horizon_part]
impl MenuPart for ProcessingKeySlot {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container != MenuContainer::Main {
            return;
        }
        let processing = items::is_key(host, event.stack)
            && items::key_program(event.stack).is_some_and(|program| program.kind == nexus_engine::ProgramKind::Processing);
        event.may_place = processing;
        event.max_stack = 1;
    }
}

/// L'infobulle d'une clé USB : ce que fait son programme, et avec quoi.
pub struct KeyTooltip;

#[mod_api::horizon_part]
impl ItemPart for KeyTooltip {
    fn tooltip(&self, host: &dyn ClientHost, event: &mut TooltipEvent<'_>) {
        let tr = |key: &str, fallback: &str| host.translate(key).unwrap_or_else(|| fallback.to_owned());
        let Some(program) = items::key_program(event.stack) else {
            event.lines.push((Text::literal(tr("nexus.key.blank", "Vierge : s'écrit depuis le PC")), u32::MAX));
            return;
        };
        let name = |identity: &mod_api::Compound| {
            ItemStack::from_nbt(host, identity).map_or_else(|| "?".to_owned(), |stack| host.hover_name(&stack))
        };
        for (identity, count) in &program.outputs {
            event.lines.push((Text::literal(format!("→ {count} × {}", name(identity))), u32::MAX));
        }
        event.lines.push((Text::literal(tr("nexus.key.uses", "Avec :")), u32::MAX));
        for (identity, count) in &program.inputs {
            event.lines.push((Text::literal(format!("  {count} × {}", name(identity))), u32::MAX));
        }
        let kind = match program.kind {
            nexus_engine::ProgramKind::Craft => tr("nexus.key.craft", "Recette d'établi : un fabricateur"),
            nexus_engine::ProgramKind::Processing => tr("nexus.key.processing", "Traitement : un automate"),
        };
        event.lines.push((Text::literal(kind), u32::MAX));
        if program.chance < nexus_engine::CERTAIN {
            let percent = f64::from(program.chance) / 10_000.0;
            event.lines.push((Text::literal(format!("{} : {percent} %", tr("nexus.key.chance", "Chance"))), u32::MAX));
        }
    }
}

/// Le switch : il reçoit l'énergie comme un lecteur ; son entrée est la fibre ou le cuivre, sa
/// sortie un faisceau (spec 1.3).
pub struct SwitchPart {
    world: Arc<World>,
}

#[mod_api::horizon_part]
impl BlockPart for SwitchPart {
    fn on_block_state_change(&self, level: LevelSide, event: &mut OnBlockStateChangeEvent) {
        notice(&self.world, level, event);
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for SwitchPart {
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        if !feed_from_buffer(&self.world, host, event) {
            *event.reply = BlockEntityTickReply::Unchanged;
        }
    }
}

/// Un bloc de faisceau : il se pose seulement contre un switch ou contre le bout d'un faisceau,
/// et retient de quel côté il vient (`from`). Une ligne ne se ramifie pas.
pub struct BundlePart {
    world: Arc<World>,
}

#[mod_api::horizon_part]
impl BlockPart for BundlePart {
    fn on_block_state_change(&self, level: LevelSide, event: &mut OnBlockStateChangeEvent) {
        notice(&self.world, level, event);
    }

    fn state_for_placement(&self, level: &dyn LevelHost, event: &mut StateForPlacementEvent<'_>) -> Option<Option<BlockState>> {
        let clicked = event.context.hit_pos;
        let fits = (!event.context.replace_clicked)
            .then(|| level.block_state([clicked.x, clicked.y, clicked.z]))
            .flatten()
            .is_some_and(|state| match level.state_block(state) {
                Some(id) if id.starts_with("nexus:switch_") => true,
                Some(BUNDLE) => level.state_property(state, "to") == Some("none"),
                _ => false,
            });
        if !fits {
            return Some(None);
        }
        let from = nexus_engine::Side::ALL[event.context.face.opposite() as usize];
        level.state_with_property(event.state, "from", side_name(from)).map(Some)
    }
}
