//! L'écran du fabricateur (spec 7.5) : ses neuf clés USB, et ce qu'il fait.
//!
//! Les clés sont de vrais emplacements du conteneur du bloc : le jeu les dessine, les garde et
//! les fait tomber quand le bloc est cassé. Le moteur n'en tient qu'une copie des programmes,
//! relue quand les clés changent ; une commande garde de toute façon sa copie des programmes de
//! son plan. L'état (au travail, en attente, sans énergie) passe par les données du menu.

use mod_api::{ClientHost, DrawContext, Screen};

/// Le menu déclaré dans `data/nexus/horizon/menu/fabricator.json`.
pub const MENU: &str = "nexus:fabricator";

pub const STATUS_WAITING: i32 = 0;
pub const STATUS_WORKING: i32 = 1;
pub const STATUS_UNPOWERED: i32 = 2;

const CELL: f32 = 18.0;
const GRID_X: f32 = 62.0;
const GRID_Y: f32 = 17.0;

pub fn screen() -> Screen {
    let slots = (0..9).map(|index| Some([GRID_X + (index % 3) as f32 * CELL, GRID_Y + (index / 3) as f32 * CELL])).collect();
    Screen {
        width: 176.0,
        height: 166.0,
        slots,
        inventory_y: 84.0,
        inventory_x: 8.0,
        own_labels: false,
        own_background: false,
        recipe_book: None,
        recipe_book_toggle: None,
    }
}

fn tr(host: &dyn ClientHost, key: &str, fallback: &str) -> String {
    host.translate(key).unwrap_or_else(|| fallback.to_owned())
}

/// L'état, à gauche de la grille ; et ce qui reste du lot en cours.
pub fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], data: &[i32]) {
    let (status, color) = match data.first().copied().unwrap_or(STATUS_WAITING) {
        STATUS_WORKING => (tr(host, "nexus.fabricator.working", "Au travail"), 0xFF00_7F00),
        STATUS_UNPOWERED => (tr(host, "nexus.fabricator.unpowered", "Sans énergie"), 0xFFAA_0000),
        _ => (tr(host, "nexus.fabricator.waiting", "En attente"), 0xFF40_4040),
    };
    draw.text(&status, [origin[0] + 8.0, origin[1] + 22.0], color, false);
    let left = data.get(1).copied().unwrap_or(0);
    if left > 0 {
        let line = format!("{left} craft(s)");
        draw.text(&line, [origin[0] + 8.0, origin[1] + 34.0], 0xFF40_4040, false);
    }
}
