//! L'écran d'une baie (spec 6) : ses serveurs, et les supports de chaque serveur.
//!
//! Le client ne voit pas le moteur : la baie publie son état dans les données du menu (une valeur
//! par emplacement de serveur, puis une par support : famille, niveau et remplissage ; pour un
//! serveur de calcul, ses 2 processeurs puis ses 4 barrettes de RAM à la place). Les clics
//! deviennent des boutons du menu, que le serveur applique avec la pile portée par la souris. La
//! case d'insertion, à droite de la barre d'outils, range ce qu'on y pose (un serveur dans le
//! premier emplacement libre, un support dans la première place libre d'un serveur).

use mod_api::{DrawContext, Host, ItemStack, Screen};
use nexus_engine::{COMPUTE_PARTS, Device, MediumFamily, Part, Processor, RamStick, ServerKind, Tier, SERVER_SLOT_MEDIA};

use crate::items;

/// Le menu déclaré dans `data/nexus/horizon/menu/rack.json`.
pub const MENU: &str = "nexus:rack";
pub const RACK: &str = "nexus:rack";
pub const LARGE_RACK: &str = "nexus:large_rack";

/// Les données du menu : 8 serveurs, puis 8 supports par serveur.
pub const DATA_SLOTS: usize = 8 + 8 * SERVER_SLOT_MEDIA;

const CELL: f32 = 18.0;
const SERVER_X: f32 = 8.0;
const MEDIA_X: f32 = SERVER_X + CELL + 6.0;
const TOP: f32 = 18.0;
const WIDTH: f32 = MEDIA_X + SERVER_SLOT_MEDIA as f32 * CELL + 20.0;

/// La disposition d'une baie : une ligne par emplacement de serveur.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub servers: usize,
}

impl Layout {
    pub fn of(block: &str) -> Layout {
        Layout { servers: if block == LARGE_RACK { 8 } else { 4 } }
    }

    fn inventory_y(&self) -> f32 {
        TOP + self.servers as f32 * CELL + 14.0
    }

    pub fn screen(&self) -> Screen {
        let inventory_y = self.inventory_y();
        Screen {
            width: WIDTH,
            height: inventory_y + 82.0,
            // La case d'insertion, à droite de la barre d'outils.
            slots: vec![Some(crate::blocks::slot([8.0 + 9.0 * CELL + 6.0, inventory_y + 58.0]))],
            inventory_y,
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

    fn server_cell(&self, server: usize) -> [f32; 2] {
        [SERVER_X, TOP + server as f32 * CELL]
    }

    fn medium_cell(&self, server: usize, medium: usize) -> [f32; 2] {
        [MEDIA_X + medium as f32 * CELL, TOP + server as f32 * CELL]
    }

    /// La case sous ce point (relatif à l'écran).
    pub fn hit(&self, at: [f32; 2]) -> Option<RackAction> {
        let row = ((at[1] - TOP) / CELL).floor();
        if at[1] < TOP || row < 0.0 || row as usize >= self.servers {
            return None;
        }
        let server = row as usize;
        if at[0] >= SERVER_X && at[0] < SERVER_X + CELL {
            return Some(RackAction::Server(server));
        }
        let column = ((at[0] - MEDIA_X) / CELL).floor();
        (at[0] >= MEDIA_X && (column as usize) < SERVER_SLOT_MEDIA)
            .then(|| RackAction::Medium(server * SERVER_SLOT_MEDIA + column as usize))
    }
}

/// Un clic sur une case de la baie : la pile portée y entre, ou ce qui y est sort dans la main.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RackAction {
    /// L'emplacement de serveur `n`.
    Server(usize),
    /// La place de support `n` (serveur × 8 + support) ; pour un serveur de calcul, la place de
    /// pièce `support` (0 et 1 : processeurs ; 2 à 5 : barrettes).
    Medium(usize),
}

impl RackAction {
    pub fn id(self) -> i32 {
        match self {
            RackAction::Server(index) => (1 << 8) | index as i32,
            RackAction::Medium(index) => (2 << 8) | index as i32,
        }
    }

    pub fn from_id(id: i32) -> Option<RackAction> {
        let index = (id & 0xFF) as usize;
        match id >> 8 {
            1 if index < 8 => Some(RackAction::Server(index)),
            2 if index < 8 * SERVER_SLOT_MEDIA => Some(RackAction::Medium(index)),
            _ => None,
        }
    }
}

// --- Données du menu ----------------------------------------------------------------------------

fn server_code(kind: Option<ServerKind>) -> i32 {
    match kind {
        None => 0,
        Some(ServerKind::Storage) => 1,
        Some(ServerKind::AdvancedStorage) => 2,
        Some(ServerKind::Compute) => 3,
        Some(ServerKind::Ups(Tier::One)) => 4,
        Some(ServerKind::Ups(_)) => 5,
        Some(ServerKind::Network) => 6,
    }
}

fn server_of(code: i32) -> Option<ServerKind> {
    match code {
        1 => Some(ServerKind::Storage),
        2 => Some(ServerKind::AdvancedStorage),
        3 => Some(ServerKind::Compute),
        4 => Some(ServerKind::Ups(Tier::One)),
        5 => Some(ServerKind::Ups(Tier::Two)),
        6 => Some(ServerKind::Network),
        _ => None,
    }
}

/// Le code d'une pièce dans les données du menu : 1 à 6 pour les processeurs, 7 à 10 pour les
/// barrettes ; 0 pour une place libre.
fn part_code(part: Option<Part>) -> i32 {
    match part {
        None => 0,
        Some(Part::Processor(processor)) => 1 + processor.index() as i32,
        Some(Part::Ram(stick)) => 7 + stick.index() as i32,
    }
}

fn part_of(code: i32) -> Option<Part> {
    let code = usize::try_from(code).ok()?;
    match code {
        1..=6 => Some(Part::Processor(Processor::ALL[code - 1])),
        7..=10 => Some(Part::Ram(RamStick::ALL[code - 7])),
        _ => None,
    }
}

/// L'état d'une baie pour son écran : le serveur de chaque emplacement, puis pour chaque support
/// sa famille et son niveau (4 bits) et son remplissage en pourcent (au-dessus) ; pour un serveur
/// de calcul, le code de chacune de ses pièces.
pub fn data(device: &Device, balance: &nexus_engine::Balance) -> Vec<i32> {
    let mut data = vec![0; DATA_SLOTS];
    for (index, server) in device.servers().iter().enumerate().take(8) {
        data[index] = server_code(*server);
        if *server == Some(ServerKind::Compute) {
            for place in 0..COMPUTE_PARTS {
                let part = device.parts().get(index * COMPUTE_PARTS + place).copied().flatten();
                data[8 + index * SERVER_SLOT_MEDIA + place] = part_code(part);
            }
        }
    }
    for (index, medium) in device.slots().iter().enumerate().take(8 * SERVER_SLOT_MEDIA) {
        if let Some(medium) = medium {
            let kind = (medium.family().index() * 3 + medium.tier().index() + 1) as i32;
            let capacity = medium.capacity(balance).max(1);
            let percent = (medium.used() * 100 / capacity).min(100) as i32;
            data[8 + index] = kind | (percent << 4);
        }
    }
    data
}

/// Un support décrit par les données du menu : (famille, niveau, remplissage).
fn medium_of(code: i32) -> Option<(MediumFamily, Tier, i32)> {
    let kind = (code & 0xF) as usize;
    let family = MediumFamily::ALL.get(kind.checked_sub(1)? / 3).copied()?;
    let tier = Tier::ALL.get((kind - 1) % 3).copied()?;
    Some((family, tier, code >> 4))
}

// --- Dessin -------------------------------------------------------------------------------------

const SLOT_DARK: u32 = 0xFF37_3737;
const SLOT_LIGHT: u32 = 0xFFFF_FFFF;
const SLOT_FILL: u32 = 0xFF8B_8B8B;

fn slot_frame(draw: &mut dyn DrawContext, [x, y]: [f32; 2]) {
    draw.fill([x, y, CELL, CELL], SLOT_FILL);
    draw.fill([x, y, CELL - 1.0, 1.0], SLOT_DARK);
    draw.fill([x, y, 1.0, CELL - 1.0], SLOT_DARK);
    draw.fill([x + 1.0, y + CELL - 1.0, CELL - 1.0, 1.0], SLOT_LIGHT);
    draw.fill([x + CELL - 1.0, y + 1.0, 1.0, CELL - 1.0], SLOT_LIGHT);
}

/// Dessine les serveurs et leurs supports, d'après les données du menu.
pub fn draw(layout: Layout, host: &dyn Host, draw: &mut dyn DrawContext, origin: [f32; 2], data: &[i32]) {
    let at = |[x, y]: [f32; 2]| [origin[0] + x, origin[1] + y];
    for server in 0..layout.servers {
        let cell = at(layout.server_cell(server));
        slot_frame(draw, cell);
        let kind = server_of(data.get(server).copied().unwrap_or(0));
        if let Some(stack) = kind.and_then(|kind| items::server_stack(host, kind, &[], &[])) {
            draw.item_stack(&stack, [cell[0] + 1.0, cell[1] + 1.0], 16.0);
        }
        if kind == Some(ServerKind::Compute) {
            for place in 0..COMPUTE_PARTS {
                let cell = at(layout.medium_cell(server, place));
                slot_frame(draw, cell);
                let code = data.get(8 + server * SERVER_SLOT_MEDIA + place).copied().unwrap_or(0);
                if let Some(stack) = part_of(code).and_then(|part| items::part_stack(host, part)) {
                    draw.item_stack(&stack, [cell[0] + 1.0, cell[1] + 1.0], 16.0);
                }
            }
            continue;
        }
        let places = kind.map_or(0, ServerKind::media);
        for medium in 0..places {
            let cell = at(layout.medium_cell(server, medium));
            slot_frame(draw, cell);
            let code = data.get(8 + server * SERVER_SLOT_MEDIA + medium).copied().unwrap_or(0);
            if let Some((family, tier, percent)) = medium_of(code) {
                if let Some(stack) = medium_item(host, family, tier) {
                    draw.item_stack(&stack, [cell[0] + 1.0, cell[1] + 1.0], 16.0);
                }
                // Le remplissage, en barre sous l'objet.
                let width = (CELL - 4.0) * percent as f32 / 100.0;
                draw.fill([cell[0] + 2.0, cell[1] + CELL - 3.0, CELL - 4.0, 1.0], 0xFF00_0000);
                draw.fill([cell[0] + 2.0, cell[1] + CELL - 3.0, width, 1.0], 0xFF55_FF55);
            }
        }
    }
}

fn medium_item(host: &dyn Host, family: MediumFamily, tier: Tier) -> Option<ItemStack> {
    let record = crate::persist::MediumRecord { family, tier, contents: Vec::new() };
    items::medium_stack(host, &record)
}

/// L'infobulle d'une case : le support et son remplissage.
pub fn tooltip(layout: Layout, data: &[i32], at: [f32; 2], name: impl Fn(&ItemStack) -> String, host: &dyn Host) -> Vec<String> {
    match layout.hit(at) {
        Some(RackAction::Medium(index)) if server_of(data.get(index / SERVER_SLOT_MEDIA).copied().unwrap_or(0)) == Some(ServerKind::Compute) => {
            let part = part_of(data.get(8 + index).copied().unwrap_or(0));
            part.and_then(|part| items::part_stack(host, part)).map(|stack| vec![name(&stack)]).unwrap_or_default()
        }
        Some(RackAction::Medium(index)) => {
            let Some((family, tier, percent)) = data.get(8 + index).copied().and_then(medium_of) else { return Vec::new() };
            let Some(stack) = medium_item(host, family, tier) else { return Vec::new() };
            vec![name(&stack), format!("{percent} %")]
        }
        Some(RackAction::Server(index)) => {
            let Some(kind) = server_of(data.get(index).copied().unwrap_or(0)) else { return Vec::new() };
            items::server_stack(host, kind, &[], &[]).map(|stack| vec![name(&stack)]).unwrap_or_default()
        }
        None => Vec::new(),
    }
}
