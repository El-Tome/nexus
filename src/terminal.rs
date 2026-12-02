//! Le terminal du PC de bureau (spec 10) : disposition et dessin de ses onglets.
//!
//! L'écran est celui du menu `nexus:terminal` : le jeu y place et gère l'inventaire du joueur ;
//! Nexus dessine par-dessus les onglets, puis celui qui est ouvert :
//! - stock : la recherche, la grille du stock et sa barre de défilement. La grille n'est pas
//!   faite d'emplacements : c'est une liste que le serveur tient à jour ;
//! - programmes : une grille d'établi fantôme (un clic y copie l'objet porté, sans le prendre),
//!   la recette qu'elle donne et le bouton qui l'écrit sur une clé USB vierge de l'inventaire.
//!
//! Le seul emplacement du menu est la case de dépôt, à droite de la barre d'outils : ce qu'on y
//! met (à la main ou par maj + clic) entre dans le réseau à la cadence du PC.

use mod_api::client::hud_layout::PoseOp;
use mod_api::{DrawContext, GuiDraw, Host, ItemStack, Screen, Text};

use crate::terminal_client::{short_count, Cell, Draft, Sort, Tab};

/// Le menu déclaré dans `data/nexus/horizon/menu/terminal.json`.
pub const MENU: &str = "nexus:terminal";

/// Réglages du joueur (spec 10) : la taille de la grille.
pub const COLUMNS_SETTING: &str = "terminal.columns";
pub const ROWS_SETTING: &str = "terminal.rows";

const CELL: f32 = 18.0;
const GRID_X: f32 = 8.0;
const GRID_Y: f32 = 18.0;
const SCROLLBAR_WIDTH: f32 = 12.0;
const SEARCH_WIDTH: f32 = 90.0;
/// Un bouton d'onglet, en haut à gauche.
const TAB: f32 = 16.0;
/// Couleur des libellés vanilla.
const LABEL: u32 = 0xFF40_4040;

/// Couleurs d'un emplacement vanilla.
const SLOT_DARK: u32 = 0xFF37_3737;
const SLOT_LIGHT: u32 = 0xFFFF_FFFF;
const SLOT_FILL: u32 = 0xFF8B_8B8B;

/// La taille de la grille. Par défaut, celle d'un double coffre : 9 × 6.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub columns: u32,
    pub rows: u32,
}

impl Layout {
    /// La disposition choisie par le joueur. Côté serveur, les réglages n'existent pas : la
    /// disposition par défaut sert, ce qui ne change rien au menu (son seul emplacement est caché).
    pub fn of(host: &dyn Host) -> Layout {
        let read = |key: &str, min: u32, max: u32, default: u32| {
            let value = host.setting("nexus", key).and_then(|text| text.trim().parse::<f64>().ok());
            value.map_or(default, |value| (value.round() as u32).clamp(min, max))
        };
        Layout { columns: read(COLUMNS_SETTING, 9, 18, 9), rows: read(ROWS_SETTING, 3, 12, 6) }
    }

    pub fn width(&self) -> f32 {
        GRID_X + self.columns as f32 * CELL + 4.0 + SCROLLBAR_WIDTH + 7.0
    }

    pub fn height(&self) -> f32 {
        self.inventory_y() + 82.0
    }

    fn inventory_y(&self) -> f32 {
        GRID_Y + self.rows as f32 * CELL + 14.0
    }

    /// L'inventaire du joueur, centré sous la grille.
    fn inventory_x(&self) -> f32 {
        GRID_X + ((self.columns - 9) as f32 * CELL / 2.0).floor()
    }

    pub fn screen(&self) -> Screen {
        Screen {
            width: self.width(),
            height: self.height(),
            slots: vec![Some(self.deposit_slot())],
            inventory_y: self.inventory_y(),
            inventory_x: self.inventory_x(),
            // Les onglets prennent la place du titre ; « Inventaire » est écrit par Nexus.
            own_labels: true,
            own_background: false,
            recipe_book: None,
            recipe_book_toggle: None,
        }
    }

    /// La case de dépôt : sous la barre de défilement, à hauteur de la barre d'outils.
    fn deposit_slot(&self) -> [f32; 2] {
        let [x, ..] = self.scrollbar();
        [x + 1.0, self.inventory_y() + 58.0]
    }

    /// Le coin haut-gauche de la case `index` (visible) de la grille, relatif à l'écran.
    fn cell(&self, index: u32) -> [f32; 2] {
        [GRID_X + (index % self.columns) as f32 * CELL, GRID_Y + (index / self.columns) as f32 * CELL]
    }

    /// La case visible sous ce point (relatif à l'écran), s'il y en a une.
    fn cell_at(&self, at: [f32; 2]) -> Option<u32> {
        let (x, y) = (at[0] - GRID_X, at[1] - GRID_Y);
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let (column, row) = ((x / CELL) as u32, (y / CELL) as u32);
        (column < self.columns && row < self.rows).then_some(row * self.columns + column)
    }

    fn scrollbar(&self) -> [f32; 4] {
        [GRID_X + self.columns as f32 * CELL + 4.0, GRID_Y, SCROLLBAR_WIDTH, self.rows as f32 * CELL]
    }

    fn search(&self) -> [f32; 4] {
        [self.width() - 7.0 - SEARCH_WIDTH, 4.0, SEARCH_WIDTH, 11.0]
    }

    fn sort_button(&self) -> [f32; 4] {
        let [x, ..] = self.search();
        [x - 14.0, 3.0, 12.0, 12.0]
    }

    fn tab_button(&self, index: usize) -> [f32; 4] {
        [GRID_X + index as f32 * (TAB + 2.0), 1.0, TAB, TAB]
    }

    /// La case `index` de la grille de programme.
    fn draft_cell(&self, index: usize) -> [f32; 2] {
        [GRID_X + (index % 3) as f32 * CELL, GRID_Y + (index / 3) as f32 * CELL]
    }

    fn result_cell(&self) -> [f32; 2] {
        [GRID_X + 3.0 * CELL + 22.0, GRID_Y + CELL]
    }

    fn write_button(&self) -> [f32; 4] {
        [GRID_X + 3.0 * CELL + 50.0, GRID_Y + CELL, 50.0, CELL]
    }

    fn clear_button(&self) -> [f32; 4] {
        [GRID_X + 3.0 * CELL + 50.0, GRID_Y, 50.0, 14.0]
    }

    /// Ce qui est sous ce point (relatif à l'écran), dans l'onglet `tab`.
    pub fn hit(&self, at: [f32; 2], tab: Tab) -> Hit {
        let inside = |[x, y, w, h]: [f32; 4]| at[0] >= x && at[0] < x + w && at[1] >= y && at[1] < y + h;
        if let Some(index) = (0..Tab::ALL.len()).find(|&index| inside(self.tab_button(index))) {
            return Hit::Tab(Tab::ALL[index]);
        }
        if tab == Tab::Programs {
            let cell = |[x, y]: [f32; 2]| [x, y, CELL, CELL];
            return if let Some(index) = (0..9).find(|&index| inside(cell(self.draft_cell(index)))) {
                Hit::DraftCell(index as u32)
            } else if inside(cell(self.result_cell())) {
                Hit::Result
            } else if inside(self.write_button()) {
                Hit::Write
            } else if inside(self.clear_button()) {
                Hit::ClearDraft
            } else {
                Hit::Nothing
            };
        }
        if inside(self.search()) {
            Hit::Search
        } else if inside(self.sort_button()) {
            Hit::Sort
        } else if inside(self.scrollbar()) {
            let [_, y, _, h] = self.scrollbar();
            Hit::Scrollbar(((at[1] - y) / h).clamp(0.0, 1.0))
        } else if let Some(index) = self.cell_at(at) {
            Hit::Cell(index)
        } else {
            Hit::Nothing
        }
    }
}

/// Ce qu'un clic touche dans l'écran du terminal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Search,
    Sort,
    /// La barre de défilement, à cette hauteur (0 en haut, 1 en bas).
    Scrollbar(f32),
    /// Une case visible de la grille.
    Cell(u32),
    Tab(Tab),
    /// Une case de la grille de programme.
    DraftCell(u32),
    /// Le résultat de la grille de programme.
    Result,
    Write,
    ClearDraft,
    Nothing,
}

/// Ce que le joueur demande au serveur, codé dans l'identifiant d'un bouton du menu
/// (`menu_button`) : 4 bits d'action, 28 bits de type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Ranger la pile portée par la souris.
    Deposit,
    /// Prendre une pile de ce type dans la main (clic gauche).
    TakeStack(u32),
    /// En prendre une demi-pile (clic droit).
    TakeHalf(u32),
    /// Prendre une pile vers l'inventaire (maj + clic).
    TakeToInventory(u32),
    /// Copier l'objet porté dans la case `n` de la grille de programme, ou la vider main vide.
    DraftCell(u32),
    /// Vider la grille de programme.
    ClearDraft,
    /// Écrire la recette de la grille sur une clé USB vierge de l'inventaire.
    Write,
}

const KEY_BITS: u32 = 28;
const KEY_MASK: u32 = (1 << KEY_BITS) - 1;

impl Action {
    pub fn id(self) -> Option<i32> {
        let (kind, key) = match self {
            Action::Deposit => (0, 0),
            Action::TakeStack(key) => (1, key),
            Action::TakeHalf(key) => (2, key),
            Action::TakeToInventory(key) => (3, key),
            Action::DraftCell(index) => (4, index),
            Action::ClearDraft => (5, 0),
            Action::Write => (6, 0),
        };
        (key <= KEY_MASK).then(|| ((kind << KEY_BITS) | key) as i32)
    }

    pub fn from_id(id: i32) -> Option<Action> {
        let id = u32::try_from(id).ok()?;
        let key = id & KEY_MASK;
        match id >> KEY_BITS {
            0 => Some(Action::Deposit),
            1 => Some(Action::TakeStack(key)),
            2 => Some(Action::TakeHalf(key)),
            3 => Some(Action::TakeToInventory(key)),
            4 if key < 9 => Some(Action::DraftCell(key)),
            5 => Some(Action::ClearDraft),
            6 => Some(Action::Write),
            _ => None,
        }
    }
}

fn offset(origin: [f32; 2], rect: [f32; 4]) -> [f32; 4] {
    [origin[0] + rect[0], origin[1] + rect[1], rect[2], rect[3]]
}

/// Un emplacement dessiné à la manière de vanilla : ombre en haut à gauche, lumière en bas à
/// droite.
fn slot_frame(draw: &mut dyn DrawContext, at: [f32; 2]) {
    let [x, y] = at;
    draw.fill([x, y, CELL, CELL], SLOT_FILL);
    draw.fill([x, y, CELL - 1.0, 1.0], SLOT_DARK);
    draw.fill([x, y, 1.0, CELL - 1.0], SLOT_DARK);
    draw.fill([x + 1.0, y + CELL - 1.0, CELL - 1.0, 1.0], SLOT_LIGHT);
    draw.fill([x + CELL - 1.0, y + 1.0, 1.0, CELL - 1.0], SLOT_LIGHT);
}

/// Une quantité à demi-taille, calée sur le coin bas-droit `corner` : 4 caractères tiennent dans
/// une case sans déborder sur la voisine.
fn small_count(draw: &mut dyn DrawContext, text: &str, corner: [f32; 2]) {
    let width = draw.text_width(text) / 2.0;
    let commands = [
        GuiDraw::Push(vec![PoseOp::Translate(corner[0] - width, corner[1] - 4.0), PoseOp::Scale(0.5, 0.5)]),
        GuiDraw::Text { text: Text::literal(text), x: 0, y: 0, color: 0xFFFF_FFFF, shadow: true },
        GuiDraw::Pop,
    ];
    let _ = draw.gui_paint(&commands);
}

/// Les textes de l'écran, traduits côté client.
pub struct Labels {
    pub inventory: String,
    pub write: String,
    pub clear: String,
    /// Le message du serveur sur la grille de programme, déjà traduit.
    pub notice: String,
}

/// Ce que l'écran montre : l'onglet ouvert, et pour le stock la recherche, le tri, les cases
/// visibles et le défilement ; pour les programmes, la grille reçue du serveur.
pub struct View<'a> {
    pub tab: Tab,
    /// L'icône de chaque onglet, dans l'ordre de [`Tab::ALL`].
    pub tab_icons: &'a [Option<ItemStack>],
    pub labels: &'a Labels,
    pub search: &'a str,
    pub focused: bool,
    pub sort: Sort,
    pub cells: &'a [Cell],
    pub scroll: u32,
    pub max_scroll: u32,
    pub draft: &'a Draft,
}

fn button(draw: &mut dyn DrawContext, [x, y, w, h]: [f32; 4], label: &str, pressed: bool) {
    draw.fill([x, y, w, h], 0xFF37_3737);
    draw.fill([x + 1.0, y + 1.0, w - 2.0, h - 2.0], if pressed { 0xFF8B_8B8B } else { 0xFFC6_C6C6 });
    let width = draw.text_width(label);
    draw.text(label, [x + (w - width) / 2.0, y + (h - 8.0) / 2.0], LABEL, false);
}

/// Dessine les onglets, puis celui qui est ouvert. `origin` est le coin de l'écran.
pub fn draw(layout: Layout, draw: &mut dyn DrawContext, origin: [f32; 2], view: &View<'_>) {
    for (index, tab) in Tab::ALL.into_iter().enumerate() {
        let [x, y, w, h] = offset(origin, layout.tab_button(index));
        let active = tab == view.tab;
        draw.fill([x, y, w, h], 0xFF37_3737);
        draw.fill([x + 1.0, y + 1.0, w - 2.0, h - 2.0], if active { 0xFFFF_FFFF } else { 0xFF8B_8B8B });
        if let Some(icon) = view.tab_icons.get(index).cloned().flatten() {
            draw.item_stack(&icon, [x + 2.0, y + 2.0], 12.0);
        }
    }
    let label = [origin[0] + layout.inventory_x(), origin[1] + layout.inventory_y() - 11.0];
    draw.text(&view.labels.inventory, label, LABEL, false);
    match view.tab {
        Tab::Stock => draw_stock(layout, draw, origin, view),
        Tab::Programs => draw_programs(layout, draw, origin, view),
    }
}

fn draw_programs(layout: Layout, draw: &mut dyn DrawContext, origin: [f32; 2], view: &View<'_>) {
    let at = |[x, y]: [f32; 2]| [origin[0] + x, origin[1] + y];
    for index in 0..9 {
        let cell = at(layout.draft_cell(index));
        slot_frame(draw, cell);
        if let Some(stack) = view.draft.grid.get(index).cloned().flatten() {
            draw.gui_draw_item_with(&stack, [cell[0] + 1.0, cell[1] + 1.0], Some(""));
        }
    }
    let result = at(layout.result_cell());
    draw.text("→", [result[0] - 14.0, result[1] + 5.0], LABEL, false);
    slot_frame(draw, result);
    if let Some(stack) = &view.draft.result {
        draw.gui_draw_item_with(stack, [result[0] + 1.0, result[1] + 1.0], None);
    }
    button(draw, offset(origin, layout.write_button()), &view.labels.write, false);
    button(draw, offset(origin, layout.clear_button()), &view.labels.clear, false);
    if !view.labels.notice.is_empty() {
        let [x, y] = at(layout.draft_cell(6));
        draw.text(&view.labels.notice, [x + 3.0 * CELL + 6.0, y + 5.0], LABEL, false);
    }
}

fn draw_stock(layout: Layout, draw: &mut dyn DrawContext, origin: [f32; 2], view: &View<'_>) {
    let [x, y, w, h] = offset(origin, layout.search());
    let border = if view.focused { 0xFFFF_FFFF } else { 0xFFA0_A0A0 };
    draw.fill([x - 1.0, y - 1.0, w + 2.0, h + 2.0], border);
    draw.fill([x, y, w, h], 0xFF00_0000);
    let caret = if view.focused { "_" } else { "" };
    if view.search.is_empty() && !view.focused {
        draw.text("…", [x + 2.0, y + 2.0], 0xFF80_8080, false);
    } else {
        // Le texte défile vers la gauche s'il dépasse le champ.
        let mut shown: String = format!("{}{caret}", view.search);
        while shown.chars().count() > 1 && draw.text_width(&shown) > w - 4.0 {
            shown.remove(0);
        }
        draw.text(&shown, [x + 2.0, y + 2.0], 0xFFFF_FFFF, false);
    }

    let [x, y, w, h] = offset(origin, layout.sort_button());
    draw.fill([x, y, w, h], 0xFF37_3737);
    draw.fill([x + 1.0, y + 1.0, w - 2.0, h - 2.0], 0xFFC6_C6C6);
    draw.text(view.sort.label(), [x + 3.0, y + 2.0], 0xFF40_4040, false);

    for index in 0..layout.columns * layout.rows {
        let [cx, cy] = layout.cell(index);
        let at = [origin[0] + cx, origin[1] + cy];
        slot_frame(draw, at);
        if let Some(cell) = view.cells.get(index as usize) {
            draw.gui_draw_item_with(&cell.stack, [at[0] + 1.0, at[1] + 1.0], Some(""));
            small_count(draw, &short_count(cell.count), [at[0] + CELL - 1.0, at[1] + CELL - 1.0]);
        }
    }

    let [x, y, w, h] = offset(origin, layout.scrollbar());
    draw.fill([x, y, w, h], 0xFF55_5555);
    let thumb = 15.0;
    let travel = h - 2.0 - thumb;
    let ratio = if view.max_scroll == 0 { 0.0 } else { view.scroll as f32 / view.max_scroll as f32 };
    let color = if view.max_scroll == 0 { 0xFF8B_8B8B } else { 0xFFC6_C6C6 };
    draw.fill([x + 1.0, y + 1.0 + (travel * ratio).round(), w - 2.0, thumb], color);
}
