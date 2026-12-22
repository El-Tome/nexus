//! L'écran d'un port (spec 9.1) : ses neuf cases de filtre et, pour un port d'entrée, le choix
//! entre liste blanche et liste noire.
//!
//! Horizon n'a pas d'emplacements fantômes : les cases sont dessinées. Un clic avec un objet en
//! main le copie dans la case (l'objet reste en main) ; main vide, il vide la case. Un clic droit
//! sur une case d'un port d'entrée change sa façon de comparer : l'objet exact, tout son mod,
//! puis chacun de ses tags. Le serveur envoie les cases au client par un paquet
//! ([`crate::net::PortUpdate`]) ; l'état du port passe par les données du menu.

use std::sync::Mutex;

use mod_api::{ClientHost, Compound, DrawContext, Host, ItemStack, Screen, Tag};
use nexus_engine::FILTER_CELLS;

use crate::net::{PortCell, PortUpdate};

/// Le menu déclaré dans `data/nexus/horizon/menu/port.json`.
pub const MENU: &str = "nexus:port";

/// Les données du menu (2 valeurs) : l'état du port, puis son attente entre deux recherches, en
/// ticks.
pub const STATUS_WAITING: i32 = 0;
pub const STATUS_WORKING: i32 = 1;
pub const STATUS_UNPOWERED: i32 = 2;

const CELL: f32 = 18.0;
const GRID_X: f32 = 61.0;
const GRID_Y: f32 = 17.0;
/// Le bouton liste blanche / liste noire : x, y, largeur, hauteur.
const BUTTON: [f32; 4] = [8.0, 17.0, 48.0, 14.0];

pub fn is_import(block: &str) -> bool {
    block.starts_with("nexus:import_port")
}

/// L'écran : la taille d'un distributeur. Horizon demande au moins un emplacement par menu : le
/// sien est caché, aucune face ne l'atteint et rien ne peut y entrer ([`crate::blocks::PortSlot`]).
pub fn screen() -> Screen {
    Screen {
        width: 176.0,
        height: 166.0,
        slots: vec![None],
        inventory_y: 84.0,
        inventory_x: 8.0,
        armor_x: 0.0,
        armor_y: 0.0,
        offhand_x: 0.0,
        offhand_y: 0.0,
        own_labels: false,
        own_background: false,
        recipe_book: None,
        recipe_book_toggle: None,
    }
}

/// Un clic dans l'écran d'un port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortAction {
    /// La case de filtre `index` (0 à 8), au clic gauche ou droit.
    Cell { index: usize, right: bool },
    /// Liste blanche ⇄ liste noire.
    Toggle,
}

impl PortAction {
    pub fn id(self) -> i32 {
        match self {
            PortAction::Cell { index, right } => (1 << 8) | (i32::from(right) << 4) | index as i32,
            PortAction::Toggle => 2 << 8,
        }
    }

    pub fn from_id(id: i32) -> Option<PortAction> {
        match id >> 8 {
            1 => {
                let index = (id & 0xF) as usize;
                (index < FILTER_CELLS).then_some(PortAction::Cell { index, right: id & 0x10 != 0 })
            }
            2 => Some(PortAction::Toggle),
            _ => None,
        }
    }
}

fn cell_at(index: usize) -> [f32; 2] {
    [GRID_X + (index % 3) as f32 * CELL, GRID_Y + (index / 3) as f32 * CELL]
}

fn in_button(at: [f32; 2]) -> bool {
    let [x, y, w, h] = BUTTON;
    at[0] >= x && at[0] < x + w && at[1] >= y && at[1] < y + h
}

/// Ce qui est sous ce point (relatif à l'écran).
pub fn hit(at: [f32; 2], right: bool) -> Option<PortAction> {
    let column = ((at[0] - GRID_X) / CELL).floor();
    let row = ((at[1] - GRID_Y) / CELL).floor();
    if (0.0..3.0).contains(&column) && (0.0..3.0).contains(&row) {
        return Some(PortAction::Cell { index: row as usize * 3 + column as usize, right });
    }
    // Entrée : liste blanche ou noire ; sortie : commander ce qui manque.
    in_button(at).then_some(PortAction::Toggle)
}

// --- Côté client -----------------------------------------------------------------------------------

/// Comment une case compare, côté client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CellMode {
    Exact,
    /// Tout le mod de cet espace de noms (`minecraft`).
    Mod(String),
    /// Tout ce tag (`minecraft:logs`).
    Tag(String),
}

pub struct ClientCell {
    pub stack: ItemStack,
    pub mode: CellMode,
}

#[derive(Default)]
struct View {
    whitelist: bool,
    auto_order: bool,
    cells: Vec<Option<ClientCell>>,
}

/// Les cases du dernier port ouvert, reçues du serveur.
#[derive(Default)]
pub struct PortClient {
    view: Mutex<View>,
}

impl PortClient {
    fn view(&self) -> std::sync::MutexGuard<'_, View> {
        self.view.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn apply(&self, host: &dyn ClientHost, update: PortUpdate) {
        let cells = update.cells.into_iter().map(|cell| cell.and_then(|cell| decode_cell(host, cell))).collect();
        *self.view() = View { whitelist: update.whitelist, auto_order: update.auto_order, cells };
    }
}

fn decode_cell(host: &dyn ClientHost, cell: PortCell) -> Option<ClientCell> {
    let (tag, _) = Tag::from_network_bytes(&cell.nbt, None).ok()?;
    let Tag::Compound(nbt) = tag else { return None };
    let host_ref: &dyn Host = host;
    let mut stack = ItemStack::from_nbt(host_ref, &nbt)?;
    let _ = stack.set_count(1);
    let mode = match cell.mode {
        PortCell::MOD => CellMode::Mod(namespace(&nbt).unwrap_or_default()),
        PortCell::TAG => CellMode::Tag(cell.tag),
        _ => CellMode::Exact,
    };
    Some(ClientCell { stack, mode })
}

fn namespace(nbt: &Compound) -> Option<String> {
    match nbt.get(&"id".into()) {
        Some(Tag::String(id)) => id.to_string_lossy().split_once(':').map(|(ns, _)| ns.to_owned()),
        _ => None,
    }
}

// --- Dessin ----------------------------------------------------------------------------------------

const SLOT_DARK: u32 = 0xFF37_3737;
const SLOT_LIGHT: u32 = 0xFFFF_FFFF;
const SLOT_FILL: u32 = 0xFF8B_8B8B;
const LABEL: u32 = 0xFF40_4040;

fn slot_frame(draw: &mut dyn DrawContext, [x, y]: [f32; 2]) {
    draw.fill([x, y, CELL, CELL], SLOT_FILL);
    draw.fill([x, y, CELL - 1.0, 1.0], SLOT_DARK);
    draw.fill([x, y, 1.0, CELL - 1.0], SLOT_DARK);
    draw.fill([x + 1.0, y + CELL - 1.0, CELL - 1.0, 1.0], SLOT_LIGHT);
    draw.fill([x + CELL - 1.0, y + 1.0, 1.0, CELL - 1.0], SLOT_LIGHT);
}

/// Le texte d'une clé de langue, ou `fallback` si la langue ne l'a pas.
fn tr(host: &dyn ClientHost, key: &str, fallback: &str) -> String {
    host.translate(key).unwrap_or_else(|| fallback.to_owned())
}

pub fn draw(block: &str, host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], data: &[i32], client: &PortClient) {
    let at = |[x, y]: [f32; 2]| [origin[0] + x, origin[1] + y];
    let view = client.view();
    for index in 0..FILTER_CELLS {
        let cell = at(cell_at(index));
        slot_frame(draw, cell);
        let Some(Some(rule)) = view.cells.get(index) else { continue };
        draw.item_stack(&rule.stack, [cell[0] + 1.0, cell[1] + 1.0], 16.0);
        // Un repère dans le coin : « @ » pour tout le mod, « # » pour un tag.
        let badge = match rule.mode {
            CellMode::Exact => None,
            CellMode::Mod(_) => Some("@"),
            CellMode::Tag(_) => Some("#"),
        };
        if let Some(badge) = badge {
            draw.fill([cell[0] + 1.0, cell[1] + 1.0, 7.0, 9.0], 0xC000_0000);
            draw.text(badge, [cell[0] + 2.0, cell[1] + 2.0], 0xFFFF_FF55, false);
        }
    }
    let mut y = BUTTON[1];
    {
        let [x, by, w, h] = BUTTON;
        let [x, by] = at([x, by]);
        draw.fill([x, by, w, h], 0xFF37_3737);
        draw.fill([x + 1.0, by + 1.0, w - 2.0, h - 2.0], 0xFFC6_C6C6);
        let label = match (is_import(block), view.whitelist, view.auto_order) {
            (true, true, _) => tr(host, "nexus.port.whitelist", "Seulement"),
            (true, false, _) => tr(host, "nexus.port.blacklist", "Tout sauf"),
            (false, _, true) => tr(host, "nexus.port.order_on", "Auto oui"),
            (false, _, false) => tr(host, "nexus.port.order_off", "Auto non"),
        };
        let width = draw.text_width(&label);
        draw.text(&label, [x + (w - width) / 2.0, by + 3.0], LABEL, false);
        y += h + 6.0;
    }
    let (status, color) = match data.first().copied().unwrap_or(STATUS_WAITING) {
        STATUS_WORKING => (tr(host, "nexus.port.working", "Au travail"), 0xFF00_7F00),
        STATUS_UNPOWERED => (tr(host, "nexus.port.unpowered", "Sans énergie"), 0xFFAA_0000),
        _ => (tr(host, "nexus.port.waiting", "En attente"), LABEL),
    };
    draw.text(&status, at([8.0, y]), color, false);
}

/// L'infobulle sous la souris.
pub fn tooltip(block: &str, host: &dyn ClientHost, data: &[i32], at: [f32; 2], client: &PortClient) -> Vec<String> {
    let import = is_import(block);
    match hit(at, false) {
        Some(PortAction::Cell { index, .. }) => {
            let view = client.view();
            match view.cells.get(index) {
                Some(Some(rule)) => {
                    let mut lines = vec![host.hover_name(&rule.stack)];
                    lines.push(match &rule.mode {
                        CellMode::Exact => tr(host, "nexus.port.exact", "Cet objet exactement"),
                        CellMode::Mod(ns) => format!("{} {ns}", tr(host, "nexus.port.mod", "Tout le mod")),
                        CellMode::Tag(tag) => format!("{} #{tag}", tr(host, "nexus.port.tag", "Tout le tag")),
                    });
                    lines.push(tr(host, "nexus.port.cycle", "Clic droit : objet, mod ou tag"));
                    lines.push(tr(host, "nexus.port.clear", "Clic main vide : vider la case"));
                    lines
                }
                _ => vec![tr(host, "nexus.port.empty", "Clic avec un objet : le copier ici")],
            }
        }
        Some(PortAction::Toggle) if !import => {
            vec![tr(host, "nexus.port.order_help", "Auto oui : ce qui manque dans le réseau est commandé, une pile au plus")]
        }
        Some(PortAction::Toggle) => {
            let whitelist = client.view().whitelist;
            vec![if whitelist {
                tr(host, "nexus.port.whitelist_help", "Liste blanche : ne prend que ces objets")
            } else {
                tr(host, "nexus.port.blacklist_help", "Liste noire : prend tout sauf ces objets")
            }]
        }
        None => {
            // Sur l'état : l'attente entre deux recherches, quand le port ne trouve rien.
            let delay = data.get(1).copied().unwrap_or(1);
            let status = data.first().copied().unwrap_or(STATUS_WAITING);
            let y = BUTTON[1] + BUTTON[3] + 6.0;
            if status == STATUS_WAITING && at[0] >= 8.0 && at[0] < GRID_X && at[1] >= y && at[1] < y + 9.0 {
                let per_second = 20 / delay.clamp(1, 20);
                vec![format!("{} {per_second}/s", tr(host, "nexus.port.looks", "Regarde l'inventaire"))]
            } else {
                Vec::new()
            }
        }
    }
}
