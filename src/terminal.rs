//! Le terminal du PC de bureau (spec 10) : disposition et dessin de ses onglets.
//!
//! L'écran est celui du menu `nexus:terminal` : le jeu y place et gère l'inventaire du joueur ;
//! Nexus dessine par-dessus les onglets, puis celui qui est ouvert :
//! - stock : la recherche, la grille du stock et sa barre de défilement. La grille n'est pas
//!   faite d'emplacements : c'est une liste que le serveur tient à jour ;
//! - craft : l'objet choisi dans le stock, la quantité, le plan calculé par le serveur (ce qui
//!   sera pris au stock, fabriqué, ou ce qui manque) et le bouton qui lance la commande ;
//! - programmes : une grille d'établi fantôme (un clic y copie l'objet porté, sans le prendre),
//!   la recette qu'elle donne et le bouton qui l'écrit sur une clé USB vierge de l'inventaire ;
//! - état : la réserve d'énergie du réseau et ses commandes, chacune avec son bouton d'annulation.
//!
//! Le seul emplacement du menu est la case de dépôt, à droite de la barre d'outils : ce qu'on y
//! met (à la main ou par maj + clic) entre dans le réseau à la cadence du PC.

use mod_api::client::hud_layout::PoseOp;
use mod_api::{DrawContext, GuiDraw, Host, ItemStack, Screen, Text};

use crate::crafting::line_kind;
use crate::terminal_client::{short_count, Cell, CraftView, Draft, Filter, Sort, StatusView, Tab};

/// La quantité max d'une demande : ce qui tient dans un bouton du menu.
pub const MAX_AMOUNT: u64 = (1 << 27) - 1;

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
            slots: vec![Some(crate::blocks::slot(self.deposit_slot()))],
            inventory_y: self.inventory_y(),
            inventory_x: self.inventory_x(),
            armor_x: 0.0,
            armor_y: 0.0,
            offhand_x: 0.0,
            offhand_y: 0.0,
            // Les onglets prennent la place du titre ; « Inventaire » est écrit par Nexus.
            own_labels: true,
            own_background: false,
            recipe_book: None,
            recipe_book_toggle: None,
        }
    }

    /// Le cadre de la case de dépôt (avec sa bordure), relatif à l'écran.
    pub fn deposit_frame(&self) -> [f32; 4] {
        let [x, y] = self.deposit_slot();
        [x - 1.0, y - 1.0, 18.0, 18.0]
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

    /// La recherche, à droite ; elle rétrécit pour laisser la place aux onglets et aux boutons.
    fn search(&self) -> [f32; 4] {
        let tabs_end = GRID_X + Tab::ALL.len() as f32 * (TAB + 2.0);
        let x = (self.width() - 7.0 - SEARCH_WIDTH).max(tabs_end + 28.0);
        [x, 4.0, self.width() - 7.0 - x, 11.0]
    }

    fn sort_button(&self) -> [f32; 4] {
        let [x, ..] = self.search();
        [x - 14.0, 3.0, 12.0, 12.0]
    }

    fn filter_button(&self) -> [f32; 4] {
        let [x, ..] = self.sort_button();
        [x - 14.0, 3.0, 12.0, 12.0]
    }

    // --- Onglet craft : une ligne pour l'objet, une pour la quantité, une pour les boutons, puis
    // le plan.

    fn selected_cell(&self) -> [f32; 2] {
        [GRID_X, GRID_Y]
    }

    /// Les boutons de quantité : −64, −1, +1, +64.
    fn amount_button(&self, index: usize) -> [f32; 4] {
        let x = [GRID_X, GRID_X + 22.0, GRID_X + 92.0, GRID_X + 114.0][index];
        [x, GRID_Y + 20.0, 20.0, 14.0]
    }

    fn amount_text(&self) -> [f32; 2] {
        [GRID_X + 46.0, GRID_Y + 23.0]
    }

    fn compute_button(&self) -> [f32; 4] {
        [GRID_X, GRID_Y + 37.0, 50.0, 14.0]
    }

    fn launch_button(&self) -> [f32; 4] {
        [GRID_X + 52.0, GRID_Y + 37.0, 50.0, 14.0]
    }

    /// Les lignes du plan qui tiennent sous les boutons.
    fn plan_lines(&self) -> usize {
        ((self.rows as f32 * CELL - 54.0) / 10.0).max(0.0) as usize
    }

    // --- Onglet état : la réserve d'énergie, puis une commande par ligne.

    // Deux lignes de texte (énergie, chaleur des baies), puis les commandes.
    fn order_row(&self, index: usize) -> [f32; 4] {
        [GRID_X, GRID_Y + 22.0 + index as f32 * CELL, self.columns as f32 * CELL, CELL]
    }

    fn order_rows(&self) -> usize {
        ((self.rows as f32 * CELL - 22.0) / CELL).max(0.0) as usize
    }

    fn cancel_button(&self, index: usize) -> [f32; 4] {
        let [x, y, w, _] = self.order_row(index);
        [x + w - 14.0, y + 3.0, 12.0, 12.0]
    }

    fn continue_button(&self, index: usize) -> [f32; 4] {
        let [x, y, w, _] = self.order_row(index);
        [x + w - 28.0, y + 3.0, 12.0, 12.0]
    }

    // --- Onglet partage : propriétaire, trois boutons, message, cœurs, objets partagés, liens.

    /// Inviter, rejoindre (le code tapé dans la recherche), couper.
    fn share_button(&self, index: usize) -> [f32; 4] {
        let width = (self.columns as f32 * CELL - 4.0) / 3.0;
        [GRID_X + index as f32 * (width + 2.0), GRID_Y + 11.0, width, 12.0]
    }

    /// Les cœurs prêtés : moins, puis plus.
    fn cores_button(&self, plus: bool) -> [f32; 4] {
        let right = GRID_X + self.columns as f32 * CELL;
        [if plus { right - 12.0 } else { right - 26.0 }, GRID_Y + 37.0, 12.0, 11.0]
    }

    /// Les objets partagés, sur une ligne, puis la case « + ».
    fn share_cell(&self, index: usize) -> [f32; 2] {
        [GRID_X + index as f32 * CELL, GRID_Y + 49.0]
    }

    fn share_cells(&self) -> usize {
        self.columns as usize
    }

    fn tab_button(&self, index: usize) -> [f32; 4] {
        [GRID_X + index as f32 * (TAB + 2.0), 1.0, TAB, TAB]
    }

    /// La case `index` de la grille de programme.
    fn draft_cell(&self, index: usize) -> [f32; 2] {
        [GRID_X + (index % 3) as f32 * CELL, GRID_Y + (index / 3) as f32 * CELL]
    }

    /// La case de résultat `index` : en colonne à droite de la grille.
    fn result_cell(&self, index: usize) -> [f32; 2] {
        [GRID_X + 3.0 * CELL + 22.0, GRID_Y + index as f32 * CELL]
    }

    /// La colonne de boutons, à droite des résultats : vider, mode, chance, écrire.
    fn program_button(&self, row: usize) -> [f32; 4] {
        let height = if row == 3 { 15.0 } else { 12.0 };
        [GRID_X + 3.0 * CELL + 46.0, GRID_Y + row as f32 * 13.0, 54.0, height]
    }

    fn clear_button(&self) -> [f32; 4] {
        self.program_button(0)
    }

    fn mode_button(&self) -> [f32; 4] {
        self.program_button(1)
    }

    fn chance_button(&self) -> [f32; 4] {
        self.program_button(2)
    }

    fn write_button(&self) -> [f32; 4] {
        self.program_button(3)
    }

    /// Ce qui est sous ce point (relatif à l'écran), dans l'onglet `tab`.
    pub fn hit(&self, at: [f32; 2], tab: Tab) -> Hit {
        let inside = |[x, y, w, h]: [f32; 4]| at[0] >= x && at[0] < x + w && at[1] >= y && at[1] < y + h;
        if let Some(index) = (0..Tab::ALL.len()).find(|&index| inside(self.tab_button(index))) {
            return Hit::Tab(Tab::ALL[index]);
        }
        if tab == Tab::Craft {
            let delta = [-64, -1, 1, 64];
            return if let Some(index) = (0..4).find(|&index| inside(self.amount_button(index))) {
                Hit::Amount(delta[index])
            } else if inside(self.compute_button()) {
                Hit::Compute
            } else if inside(self.launch_button()) {
                Hit::Launch
            } else if let Some(line) = (0..self.plan_lines()).find(|&line| {
                inside([GRID_X, GRID_Y + 54.0 + line as f32 * 10.0, self.columns as f32 * CELL, 10.0])
            }) {
                Hit::PlanLine(line)
            } else {
                Hit::Nothing
            };
        }
        if tab == Tab::Share {
            let cell = |[x, y]: [f32; 2]| [x, y, CELL, CELL];
            return if let Some(index) = (0..3).find(|&index| inside(self.share_button(index))) {
                Hit::ShareButton(index as u8)
            } else if inside(self.cores_button(false)) {
                Hit::Cores(-1)
            } else if inside(self.cores_button(true)) {
                Hit::Cores(1)
            } else if let Some(index) = (0..self.share_cells()).find(|&index| inside(cell(self.share_cell(index)))) {
                Hit::ShareItem(index)
            } else if inside([GRID_X, GRID_Y + 25.0, self.columns as f32 * CELL, 10.0]) {
                Hit::ShareMessage
            } else if inside(self.search()) {
                // Le code d'invitation se tape dans le champ de recherche.
                Hit::Search
            } else {
                Hit::Nothing
            };
        }
        if tab == Tab::Status {
            if let Some(index) = (0..self.order_rows()).find(|&index| inside(self.continue_button(index))) {
                return Hit::ContinueOrder(index);
            }
            return match (0..self.order_rows()).find(|&index| inside(self.cancel_button(index))) {
                Some(index) => Hit::CancelOrder(index),
                None => (0..self.order_rows()).find(|&index| inside(self.order_row(index))).map_or(Hit::Nothing, Hit::Order),
            };
        }
        if tab == Tab::Programs {
            let cell = |[x, y]: [f32; 2]| [x, y, CELL, CELL];
            return if let Some(index) = (0..9).find(|&index| inside(cell(self.draft_cell(index)))) {
                Hit::DraftCell(index as u32)
            } else if let Some(index) = (0..3).find(|&index| inside(cell(self.result_cell(index)))) {
                Hit::Result(index as u32)
            } else if inside(self.write_button()) {
                Hit::Write
            } else if inside(self.clear_button()) {
                Hit::ClearDraft
            } else if inside(self.mode_button()) {
                Hit::Mode
            } else if inside(self.chance_button()) {
                Hit::Chance
            } else {
                Hit::Nothing
            };
        }
        if inside(self.search()) {
            Hit::Search
        } else if inside(self.sort_button()) {
            Hit::Sort
        } else if inside(self.filter_button()) {
            Hit::Filter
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
    /// Une case de résultat du brouillon (la recette, ou un résultat de traitement).
    Result(u32),
    Write,
    ClearDraft,
    /// Le mode du brouillon : établi ou machine.
    Mode,
    /// La chance d'un traitement.
    Chance,
    /// Le filtre du stock : tout, en stock, fabricable.
    Filter,
    /// Un bouton de quantité de l'onglet craft.
    Amount(i64),
    Compute,
    Launch,
    /// Une ligne du plan affiché.
    PlanLine(usize),
    /// La commande affichée à cette ligne de l'onglet état, ou son bouton d'annulation.
    Order(usize),
    CancelOrder(usize),
    /// Le bouton « continuer » d'une commande bloquée par la malchance.
    ContinueOrder(usize),
    /// Onglet partage : inviter (0), rejoindre (1), couper (2).
    ShareButton(u8),
    /// Une case d'objet partagé (ou la case « + » qui suit).
    ShareItem(usize),
    /// Un cœur prêté de moins (-1) ou de plus (+1).
    Cores(i32),
    /// Le message de la dernière action (son texte entier au survol).
    ShareMessage,
    Nothing,
}

/// Ce que le joueur demande au serveur, codé dans l'identifiant d'un bouton du menu
/// (`menu_button`) : 4 bits d'action, 27 bits de type ou de quantité.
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
    /// Choisir ce type pour l'onglet craft.
    Select(u32),
    /// Calculer le plan de l'objet choisi, pour cette quantité.
    Compute(u32),
    /// Lancer la commande du plan calculé.
    Launch,
    /// Annuler cette commande.
    CancelOrder(u32),
    /// Passer du mode établi au mode machine dans l'onglet programmes, et retour.
    ToggleMode,
    /// La chance suivante d'un traitement.
    NextChance,
    /// Le facteur d'essais max suivant (clic droit sur la chance).
    NextMaxTries,
    /// Onglet partage : une opération (voir [`share_op`]) et son argument (23 bits).
    Share(u32, u32),
    /// Continuer une commande bloquée par la malchance.
    ContinueOrder(u32),
}

/// 27 bits de valeur : avec 4 bits d'action, l'identifiant reste positif.
const KEY_BITS: u32 = 27;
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
            Action::Select(key) => (7, key),
            Action::Compute(amount) => (8, amount),
            Action::Launch => (9, 0),
            Action::CancelOrder(order) => (10, order),
            Action::ToggleMode => (11, 0),
            Action::NextChance => (12, 0),
            Action::ContinueOrder(order) => (13, order),
            Action::NextMaxTries => (14, 0),
            Action::Share(op, arg) => {
                if op > 15 || arg >= 1 << 23 {
                    return None;
                }
                (15, (op << 23) | arg)
            }
        };
        (key <= KEY_MASK).then_some(((kind << KEY_BITS) | key) as i32)
    }

    pub fn from_id(id: i32) -> Option<Action> {
        let id = u32::try_from(id).ok()?;
        let key = id & KEY_MASK;
        match id >> KEY_BITS {
            0 => Some(Action::Deposit),
            1 => Some(Action::TakeStack(key)),
            2 => Some(Action::TakeHalf(key)),
            3 => Some(Action::TakeToInventory(key)),
            // 0 à 11 : grille et résultats ; 16 de plus pour un clic droit ; 32 de plus pour
            // changer la face d'un ingrédient (maj + clic).
            4 if key & 15 < 12 && key < 64 => Some(Action::DraftCell(key)),
            5 => Some(Action::ClearDraft),
            6 => Some(Action::Write),
            7 => Some(Action::Select(key)),
            8 => Some(Action::Compute(key)),
            9 => Some(Action::Launch),
            10 => Some(Action::CancelOrder(key)),
            11 => Some(Action::ToggleMode),
            12 => Some(Action::NextChance),
            13 => Some(Action::ContinueOrder(key)),
            14 => Some(Action::NextMaxTries),
            15 => Some(Action::Share(key >> 23, key & ((1 << 23) - 1))),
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
    /// Le bouton de mode : « Établi » ou « Machine ».
    pub mode: String,
    /// Le bouton de chance : « 50 % ».
    pub chance: String,
    /// Le message du serveur sur la grille de programme, déjà traduit.
    pub notice: String,
    pub compute: String,
    pub launch: String,
    /// L'état du plan de l'onglet craft, déjà traduit.
    pub plan: String,
    /// Le conseil quand aucun objet n'est choisi.
    pub pick: String,
    /// Les lignes du plan, déjà écrites, avec leur sorte (voir `crafting::line_kind`).
    pub plan_lines: Vec<(String, u8)>,
    /// « Énergie : … FE ».
    pub energy: String,
    /// « Baies : 24 °C, 31 °C » ; vide sans baie.
    pub heat: String,
    /// Le texte de chaque commande de l'onglet état, déjà traduit.
    pub orders: Vec<String>,
    /// Onglet partage : le propriétaire, les trois boutons, le message, « Je partage », les
    /// cœurs prêtés.
    pub share_owner: String,
    pub share_buttons: [String; 3],
    pub share_message: String,
    pub share_title: String,
    pub share_cores: String,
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
    pub filter: Filter,
    pub craft: &'a CraftView,
    pub status: &'a StatusView,
    pub share: &'a crate::terminal_client::ShareView,
}

/// Le texte coupé avec « … » pour tenir dans `width`.
fn fit(draw: &mut dyn DrawContext, text: &str, width: f32) -> String {
    if draw.text_width(text) <= width {
        return text.to_owned();
    }
    let mut shown: String = text.to_owned();
    while !shown.is_empty() && draw.text_width(&format!("{shown}…")) > width {
        shown.pop();
    }
    format!("{shown}…")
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
        Tab::Craft => draw_craft(layout, draw, origin, view),
        Tab::Programs => draw_programs(layout, draw, origin, view),
        Tab::Status => draw_status(layout, draw, origin, view),
        Tab::Share => draw_share(layout, draw, origin, view),
    }
}

/// Les opérations de l'onglet partage, dans [`Action::Share`].
pub mod share_op {
    pub const INVITE: u32 = 0;
    pub const JOIN: u32 = 1;
    pub const CUT: u32 = 2;
    /// Partager l'objet porté par la souris.
    pub const ADD: u32 = 3;
    pub const TOGGLE_WRITE: u32 = 4;
    pub const NEXT_CAP: u32 = 5;
    pub const REMOVE: u32 = 6;
    pub const CORES_UP: u32 = 7;
    pub const CORES_DOWN: u32 = 8;
}

fn draw_share(layout: Layout, draw: &mut dyn DrawContext, origin: [f32; 2], view: &View<'_>) {
    let at = |x: f32, y: f32| [origin[0] + x, origin[1] + y];
    let width = layout.columns as f32 * CELL;
    // Le champ du code d'invitation : celui de la recherche.
    draw_search(layout, draw, origin, view);
    let owner = fit(draw, &view.labels.share_owner, width);
    draw.text(&owner, at(GRID_X, GRID_Y), LABEL, false);
    for (index, label) in view.labels.share_buttons.iter().enumerate() {
        button(draw, offset(origin, layout.share_button(index)), label, false);
    }
    let message = fit(draw, &view.labels.share_message, width);
    draw.text(&message, at(GRID_X, GRID_Y + 26.0), 0xFF00_5F00, false);
    draw.text(&view.labels.share_title, at(GRID_X, GRID_Y + 39.0), LABEL, false);
    let cores = view.labels.share_cores.clone();
    let [cx, ..] = layout.cores_button(false);
    draw.text(&cores, [origin[0] + cx - 4.0 - draw.text_width(&cores), origin[1] + GRID_Y + 39.0], LABEL, false);
    button(draw, offset(origin, layout.cores_button(false)), "-", false);
    button(draw, offset(origin, layout.cores_button(true)), "+", false);
    for index in 0..layout.share_cells() {
        let [x, y] = layout.share_cell(index);
        let cell = [origin[0] + x, origin[1] + y];
        slot_frame(draw, cell);
        match view.share.items.get(index) {
            Some((stack, write, cap)) => {
                draw.gui_draw_item_with(stack, [cell[0] + 1.0, cell[1] + 1.0], Some(""));
                // L : lecture seule, É : écriture ; un point s'il y a un plafond.
                let mark = if *write { "É" } else { "L" };
                draw.fill([cell[0] + 1.0, cell[1] + 1.0, 7.0, 9.0], 0xC000_0000);
                draw.text(mark, [cell[0] + 2.0, cell[1] + 2.0], if *write { 0xFFFF_B040 } else { 0xFF80_FF80 }, false);
                if *cap > 0 {
                    draw.fill([cell[0] + CELL - 5.0, cell[1] + 2.0, 3.0, 3.0], 0xFF55_AAFF);
                }
            }
            None if index == view.share.items.len() => {
                draw.text("+", [cell[0] + 6.0, cell[1] + 5.0], LABEL, false);
            }
            None => {}
        }
    }
    let mut y = GRID_Y + 70.0;
    for line in &view.share.links {
        if y + 9.0 > GRID_Y + layout.rows as f32 * CELL {
            break;
        }
        let text = fit(draw, line, width);
        draw.text(&text, at(GRID_X, y), LABEL, false);
        y += 10.0;
    }
}

fn draw_craft(layout: Layout, draw: &mut dyn DrawContext, origin: [f32; 2], view: &View<'_>) {
    let at = |[x, y]: [f32; 2]| [origin[0] + x, origin[1] + y];
    let Some(stack) = &view.craft.stack else {
        draw.text(&view.labels.pick, at([GRID_X, GRID_Y + 4.0]), LABEL, false);
        return;
    };
    let cell = at(layout.selected_cell());
    slot_frame(draw, cell);
    draw.gui_draw_item_with(stack, [cell[0] + 1.0, cell[1] + 1.0], Some(""));
    for (index, label) in ["-64", "-1", "+1", "+64"].into_iter().enumerate() {
        button(draw, offset(origin, layout.amount_button(index)), label, false);
    }
    let amount = view.craft.amount.to_string();
    let [x, y] = at(layout.amount_text());
    draw.text(&amount, [x + (44.0 - draw.text_width(&amount)) / 2.0, y], 0xFF00_0000, false);
    button(draw, offset(origin, layout.compute_button()), &view.labels.compute, false);
    button(draw, offset(origin, layout.launch_button()), &view.labels.launch, false);
    let [x, y, w, _] = offset(origin, layout.launch_button());
    draw.text(&view.labels.plan, [x + w + 4.0, y + 3.0], LABEL, false);
    for (line, (text, kind)) in view.labels.plan_lines.iter().take(layout.plan_lines()).enumerate() {
        let y = origin[1] + GRID_Y + 54.0 + line as f32 * 10.0;
        let color = match *kind {
            line_kind::MISSING => 0xFFAA_0000,
            line_kind::MADE => 0xFF00_5F00,
            _ => LABEL,
        };
        let text = fit(draw, text, layout.columns as f32 * CELL);
        draw.text(&text, [origin[0] + GRID_X, y], color, false);
    }
}

fn draw_status(layout: Layout, draw: &mut dyn DrawContext, origin: [f32; 2], view: &View<'_>) {
    draw.text(&view.labels.energy, [origin[0] + GRID_X, origin[1] + GRID_Y], LABEL, false);
    // Rouge si une baie est en pause, orange si une ralentit (au-dessus de 70 °C).
    let racks = &view.status.racks;
    let color = if racks.iter().any(|&(_, paused)| paused) {
        0xFFAA_0000
    } else if racks.iter().any(|&(temperature, _)| u64::from(temperature) > nexus_engine::SLOW_FROM) {
        0xFFB0_6000
    } else {
        LABEL
    };
    let heat = fit(draw, &view.labels.heat, layout.columns as f32 * CELL);
    draw.text(&heat, [origin[0] + GRID_X, origin[1] + GRID_Y + 10.0], color, false);
    for (index, (_, stack, _, state, _)) in view.status.orders.iter().take(layout.order_rows()).enumerate() {
        let [x, y, ..] = offset(origin, layout.order_row(index));
        draw.gui_draw_item_with(stack, [x + 1.0, y + 1.0], Some(""));
        let unlucky = *state == crate::crafting::UNLUCKY;
        let room = if unlucky { 30.0 } else { 16.0 };
        let text = view.labels.orders.get(index).cloned().unwrap_or_default();
        let text = fit(draw, &text, layout.columns as f32 * CELL - 20.0 - room);
        draw.text(&text, [x + 20.0, y + 5.0], LABEL, false);
        if unlucky {
            button(draw, offset(origin, layout.continue_button(index)), ">", false);
        }
        button(draw, offset(origin, layout.cancel_button(index)), "x", false);
    }
}

fn draw_programs(layout: Layout, draw: &mut dyn DrawContext, origin: [f32; 2], view: &View<'_>) {
    let at = |[x, y]: [f32; 2]| [origin[0] + x, origin[1] + y];
    let counts = view.draft.processing;
    for index in 0..9 {
        let cell = at(layout.draft_cell(index));
        slot_frame(draw, cell);
        if let Some(stack) = view.draft.grid.get(index).cloned().flatten() {
            // En mode machine, la quantité compte ; en mode établi, une par case.
            draw.gui_draw_item_with(&stack, [cell[0] + 1.0, cell[1] + 1.0], if counts { None } else { Some("") });
        }
        // La face de la machine par où entre l'ingrédient, en haut à gauche de sa case.
        let face = view.draft.faces.get(index).copied().unwrap_or(0);
        if counts && face > 0 {
            let letter = crate::programs::FACE_LETTERS[usize::from(face - 1)];
            draw.fill([cell[0] + 1.0, cell[1] + 1.0, 7.0, 9.0], 0xC000_0000);
            draw.text(letter, [cell[0] + 2.0, cell[1] + 2.0], 0xFFFF_D040, false);
        }
    }
    let first = at(layout.result_cell(0));
    draw.text("→", [first[0] - 14.0, first[1] + CELL + 5.0], LABEL, false);
    // En mode établi, seule la recette ; en mode machine, trois résultats.
    let shown = if counts { 3 } else { 1 };
    for index in 0..shown {
        let cell = at(layout.result_cell(index));
        slot_frame(draw, cell);
        if let Some(stack) = view.draft.outputs.get(index).cloned().flatten() {
            draw.gui_draw_item_with(&stack, [cell[0] + 1.0, cell[1] + 1.0], None);
        }
    }
    button(draw, offset(origin, layout.clear_button()), &view.labels.clear, false);
    button(draw, offset(origin, layout.mode_button()), &view.labels.mode, false);
    if counts {
        button(draw, offset(origin, layout.chance_button()), &view.labels.chance, false);
    }
    button(draw, offset(origin, layout.write_button()), &view.labels.write, false);
    if !view.labels.notice.is_empty() {
        // Sur la ligne d'« Inventaire », à droite.
        let width = draw.text_width(&view.labels.notice);
        let y = origin[1] + layout.inventory_y() - 11.0;
        draw.text(&view.labels.notice, [origin[0] + layout.width() - 8.0 - width, y], 0xFF00_5F00, false);
    }
}

fn draw_stock(layout: Layout, draw: &mut dyn DrawContext, origin: [f32; 2], view: &View<'_>) {
    draw_search(layout, draw, origin, view);
    draw_grid(layout, draw, origin, view);
}

/// Le champ de recherche (aussi celui du code d'invitation de l'onglet partage).
fn draw_search(layout: Layout, draw: &mut dyn DrawContext, origin: [f32; 2], view: &View<'_>) {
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
}

/// Le tri, le filtre et la grille du stock.
fn draw_grid(layout: Layout, draw: &mut dyn DrawContext, origin: [f32; 2], view: &View<'_>) {
    let [x, y, w, h] = offset(origin, layout.sort_button());
    draw.fill([x, y, w, h], 0xFF37_3737);
    draw.fill([x + 1.0, y + 1.0, w - 2.0, h - 2.0], 0xFFC6_C6C6);
    draw.text(view.sort.label(), [x + 3.0, y + 2.0], 0xFF40_4040, false);
    button(draw, offset(origin, layout.filter_button()), view.filter.label(), false);

    for index in 0..layout.columns * layout.rows {
        let [cx, cy] = layout.cell(index);
        let at = [origin[0] + cx, origin[1] + cy];
        slot_frame(draw, at);
        if let Some(cell) = view.cells.get(index as usize) {
            draw.gui_draw_item_with(&cell.stack, [at[0] + 1.0, at[1] + 1.0], Some(""));
            // Un objet qu'on ne fait que fabriquer : « + » à la place de la quantité.
            let count = if cell.count == 0 { "+".to_owned() } else { short_count(cell.count) };
            small_count(draw, &count, [at[0] + CELL - 1.0, at[1] + CELL - 1.0]);
            if cell.craftable && cell.count > 0 {
                draw.fill([at[0] + 1.0, at[1] + 1.0, 2.0, 2.0], 0xFFFF_AA00);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_survives_the_trip_as_a_positive_button_id() {
        let biggest = (1 << KEY_BITS) - 1;
        let actions = [
            Action::Deposit,
            Action::TakeStack(biggest),
            Action::TakeHalf(7),
            Action::TakeToInventory(9),
            Action::DraftCell(8),
            Action::ClearDraft,
            Action::Write,
            Action::Select(biggest),
            Action::Compute(MAX_AMOUNT as u32),
            Action::Launch,
            Action::CancelOrder(biggest),
            Action::DraftCell(11 + 16),
            Action::DraftCell(8 + 32),
            Action::ToggleMode,
            Action::NextChance,
            Action::ContinueOrder(biggest),
            Action::NextMaxTries,
            Action::Share(share_op::CORES_DOWN, 0),
            Action::Share(share_op::JOIN, 999_999),
        ];
        for action in actions {
            let id = action.id().expect("dans les bornes");
            assert!(id >= 0, "{action:?} donne {id}");
            assert_eq!(Action::from_id(id), Some(action));
        }
        assert_eq!(Action::Select(biggest + 1).id(), None);
    }
}
