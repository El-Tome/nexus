//! Le terminal côté client : le stock reçu du serveur, la recherche, le tri et le défilement
//! (spec 10). Le serveur ne sait rien de l'affichage ; le client trie et cherche lui-même.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use mod_api::{ClientHost, Compound, Host, ItemStack, Tag};

use crate::net::{CraftUpdate, ProgramUpdate, StatusUpdate, TerminalUpdate};

/// L'onglet ouvert du terminal (spec 10).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Stock,
    /// Demander une fabrication et voir son plan.
    Craft,
    /// Écrire une recette d'établi sur une clé USB.
    Programs,
    /// L'énergie du réseau et ses commandes en cours.
    Status,
    /// Le partage entre amis (spec 11.2).
    Share,
}

impl Tab {
    pub const ALL: [Tab; 5] = [Tab::Stock, Tab::Craft, Tab::Programs, Tab::Status, Tab::Share];
}

/// Ce que la grille du stock montre (spec 10, filtre « en stock » ou « fabricable »).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    /// Ce qui est en stock, et ce qui se fabrique.
    #[default]
    All,
    InStock,
    Craftable,
}

impl Filter {
    pub fn next(self) -> Filter {
        match self {
            Filter::All => Filter::InStock,
            Filter::InStock => Filter::Craftable,
            Filter::Craftable => Filter::All,
        }
    }

    /// La lettre du bouton.
    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "*",
            Filter::InStock => "S",
            Filter::Craftable => "F",
        }
    }
}

/// L'onglet craft : l'objet choisi, la quantité tapée, et le dernier plan reçu.
#[derive(Clone, Debug, Default)]
pub struct CraftView {
    /// L'objet choisi.
    pub stack: Option<ItemStack>,
    pub amount: u64,
    /// Où en est le plan (voir `crafting::PlanState`).
    pub status: u8,
    pub lines: Vec<(ItemStack, u64, u8)>,
    pub ram: u64,
}

/// L'onglet état.
#[derive(Clone, Debug, Default)]
pub struct StatusView {
    pub energy: u64,
    /// Chaque baie : sa température en dixièmes de °C, et si elle est en pause.
    pub racks: Vec<(u16, bool)>,
    /// (numéro, objet, quantité, état, crafts restants).
    pub orders: Vec<(u64, ItemStack, u64, u8, u64)>,
}

/// Le brouillon de l'onglet programmes, tel que le serveur l'a envoyé.
#[derive(Clone, Debug, Default)]
pub struct Draft {
    pub grid: Vec<Option<ItemStack>>,
    /// Les résultats, avec leurs quantités.
    pub outputs: Vec<Option<ItemStack>>,
    /// Ce qui vient de se passer (voir `programs::Notice`).
    pub notice: u8,
    pub processing: bool,
    pub chance: u8,
    pub max_tries: u8,
    pub faces: Vec<u8>,
}

/// Ordre de la grille.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    /// Les plus nombreux d'abord.
    #[default]
    Count,
    Name,
    /// Par mod, puis par nom.
    Mod,
}

impl Sort {
    pub fn next(self) -> Sort {
        match self {
            Sort::Count => Sort::Name,
            Sort::Name => Sort::Mod,
            Sort::Mod => Sort::Count,
        }
    }

    /// La lettre du bouton.
    pub fn label(self) -> &'static str {
        match self {
            Sort::Count => "#",
            Sort::Name => "A",
            Sort::Mod => "@",
        }
    }
}

/// Un type d'objet connu du client.
struct Entry {
    stack: ItemStack,
    name: String,
    /// Le nom en minuscules, pour la recherche.
    lower: String,
    /// L'espace de noms de l'objet (`minecraft`), pour `@mod`.
    namespace: String,
}

#[derive(Default)]
struct State {
    entries: HashMap<u32, Entry>,
    counts: HashMap<u32, u64>,
    /// Les types affichés, filtrés et triés ; à refaire quand `dirty`.
    view: Vec<u32>,
    dirty: bool,
    pub search: String,
    pub focused: bool,
    pub sort: Sort,
    /// Ligne du haut de la grille.
    pub scroll: u32,
    pub tab: Tab,
    pub draft: Draft,
    pub filter: Filter,
    /// Les types que le réseau sait fabriquer.
    craftable: HashSet<u32>,
    pub craft: CraftView,
    pub status: StatusView,
    pub share: ShareView,
}

/// L'onglet partage, tel que le serveur l'a envoyé.
#[derive(Clone, Debug, Default)]
pub struct ShareView {
    pub owner: String,
    pub code: u32,
    pub message: String,
    /// (objet, en écriture, plafond ou 0).
    pub items: Vec<(ItemStack, bool, u64)>,
    pub cores: u32,
    pub links: Vec<String>,
}

/// Ce qu'une case de la grille montre.
pub struct Cell {
    pub key: u32,
    pub stack: ItemStack,
    pub count: u64,
    pub name: String,
    /// Le réseau sait le fabriquer.
    pub craftable: bool,
}

#[derive(Default)]
pub struct TerminalClient {
    state: Mutex<State>,
}

impl TerminalClient {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Un paquet du serveur.
    pub fn apply(&self, host: &mut dyn ClientHost, update: TerminalUpdate) {
        let host: &dyn ClientHost = host;
        let mut state = self.state();
        if update.reset {
            state.entries.clear();
            state.counts.clear();
            state.scroll = 0;
        }
        for (key, bytes) in update.types {
            if let Some(entry) = decode_entry(host, &bytes) {
                state.entries.insert(key, entry);
            }
        }
        for (key, count) in update.counts {
            if count == 0 {
                state.counts.remove(&key);
            } else {
                state.counts.insert(key, count);
            }
        }
        if let Some(craftable) = update.craftable {
            state.craftable = craftable.into_iter().collect();
        }
        state.dirty = true;
    }

    /// Le plan de l'onglet craft, envoyé par le serveur. La quantité tapée reste celle du client.
    pub fn apply_craft(&self, host: &mut dyn ClientHost, update: CraftUpdate) {
        let host: &dyn ClientHost = host;
        let lines = update
            .lines
            .iter()
            .filter_map(|(nbt, amount, kind)| Some((decode_stack(host, nbt)?, *amount, *kind)))
            .collect();
        let mut state = self.state();
        state.craft.status = update.status;
        state.craft.lines = lines;
        state.craft.ram = update.ram;
        if let Some(stack) = update.selected.as_deref().and_then(|nbt| decode_stack(host, nbt)) {
            state.craft.stack = Some(stack);
        }
    }

    /// L'onglet état, envoyé par le serveur.
    pub fn apply_status(&self, host: &mut dyn ClientHost, update: StatusUpdate) {
        let host: &dyn ClientHost = host;
        let orders = update
            .orders
            .iter()
            .filter_map(|order| Some((order.id, decode_stack(host, &order.nbt)?, order.amount, order.state, order.remaining)))
            .collect();
        self.state().status = StatusView { energy: update.energy, racks: update.racks, orders };
    }

    pub fn craft(&self) -> CraftView {
        self.state().craft.clone()
    }

    pub fn status(&self) -> StatusView {
        self.state().status.clone()
    }

    /// L'onglet partage, envoyé par le serveur.
    pub fn apply_share(&self, host: &mut dyn ClientHost, update: crate::net::ShareUpdate) {
        let host: &dyn ClientHost = host;
        let items = update
            .items
            .iter()
            .filter_map(|line| Some((decode_stack(host, &line.nbt)?, line.write, line.cap)))
            .collect();
        self.state().share = ShareView {
            owner: update.owner,
            code: update.code,
            message: update.message,
            items,
            cores: update.cores,
            links: update.links,
        };
    }

    pub fn share(&self) -> ShareView {
        self.state().share.clone()
    }

    /// Choisit l'objet à fabriquer (une case du stock) : l'onglet craft s'ouvre, quantité 1.
    pub fn select(&self, key: u32) {
        let mut state = self.state();
        let stack = state.entries.get(&key).map(|entry| entry.stack.clone());
        state.craft = CraftView { stack, amount: 1, ..CraftView::default() };
        state.tab = Tab::Craft;
        state.focused = false;
    }

    /// Change la quantité demandée : le plan affiché ne vaut plus.
    pub fn add_amount(&self, delta: i64) {
        let mut state = self.state();
        state.craft.amount = state.craft.amount.saturating_add_signed(delta).clamp(1, crate::terminal::MAX_AMOUNT);
        state.craft.status = 0;
        state.craft.lines.clear();
    }

    pub fn filter(&self) -> Filter {
        self.state().filter
    }

    pub fn next_filter(&self) {
        let mut state = self.state();
        state.filter = state.filter.next();
        state.dirty = true;
    }

    /// La grille de programme envoyée par le serveur.
    pub fn apply_program(&self, host: &mut dyn ClientHost, update: ProgramUpdate) {
        let host: &dyn ClientHost = host;
        let decode = |bytes: &[u8]| match Tag::from_network_bytes(bytes, None) {
            Ok((Tag::Compound(nbt), _)) => ItemStack::from_nbt(host, &nbt),
            _ => None,
        };
        let draft = Draft {
            grid: update.grid.iter().map(|cell| cell.as_deref().and_then(decode)).collect(),
            outputs: update.outputs.iter().map(|cell| cell.as_deref().and_then(decode)).collect(),
            notice: update.notice,
            processing: update.processing,
            chance: update.chance,
            max_tries: update.max_tries,
            faces: update.faces,
        };
        self.state().draft = draft;
    }

    pub fn draft(&self) -> Draft {
        self.state().draft.clone()
    }

    pub fn tab(&self) -> Tab {
        self.state().tab
    }

    pub fn set_tab(&self, tab: Tab) {
        let mut state = self.state();
        state.tab = tab;
        state.focused = false;
    }

    /// Les cases visibles, de la ligne `scroll`, pour une grille de `columns` × `rows`. Refait le
    /// filtre et le tri si le stock ou la recherche ont changé.
    pub fn cells(&self, columns: u32, rows: u32) -> (Vec<Cell>, u32, u32) {
        let mut state = self.state();
        if state.dirty {
            rebuild(&mut state);
        }
        let total_rows = (state.view.len() as u32).div_ceil(columns);
        let max_scroll = total_rows.saturating_sub(rows);
        state.scroll = state.scroll.min(max_scroll);
        let start = (state.scroll * columns) as usize;
        let cells = state
            .view
            .iter()
            .skip(start)
            .take((columns * rows) as usize)
            .filter_map(|key| {
                let entry = state.entries.get(key)?;
                Some(Cell {
                    key: *key,
                    stack: entry.stack.clone(),
                    count: state.counts.get(key).copied().unwrap_or(0),
                    name: entry.name.clone(),
                    craftable: state.craftable.contains(key),
                })
            })
            .collect();
        (cells, state.scroll, max_scroll)
    }

    pub fn scroll_by(&self, rows: i32) {
        let mut state = self.state();
        state.scroll = state.scroll.saturating_add_signed(rows);
    }

    pub fn scroll_to(&self, row: u32) {
        self.state().scroll = row;
    }

    pub fn search(&self) -> (String, bool) {
        let state = self.state();
        (state.search.clone(), state.focused)
    }

    pub fn focus(&self, focused: bool) {
        self.state().focused = focused;
    }

    pub fn focused(&self) -> bool {
        self.state().focused
    }

    pub fn type_char(&self, c: char) {
        let mut state = self.state();
        if !c.is_control() && state.search.chars().count() < 40 {
            state.search.push(c);
            state.dirty = true;
            state.scroll = 0;
        }
    }

    pub fn backspace(&self) {
        let mut state = self.state();
        if state.search.pop().is_some() {
            state.dirty = true;
        }
    }

    pub fn sort(&self) -> Sort {
        self.state().sort
    }

    pub fn next_sort(&self) {
        let mut state = self.state();
        state.sort = state.sort.next();
        state.dirty = true;
    }
}

/// Un objet reçu en NBT réseau, avec sa quantité.
fn decode_stack(host: &dyn ClientHost, bytes: &[u8]) -> Option<ItemStack> {
    let (Tag::Compound(nbt), _) = Tag::from_network_bytes(bytes, None).ok()? else { return None };
    let host: &dyn Host = host;
    ItemStack::from_nbt(host, &nbt)
}

fn decode_entry(host: &dyn ClientHost, bytes: &[u8]) -> Option<Entry> {
    let (tag, _) = Tag::from_network_bytes(bytes, None).ok()?;
    let Tag::Compound(nbt) = tag else { return None };
    let host_ref: &dyn Host = host;
    let mut stack = ItemStack::from_nbt(host_ref, &nbt)?;
    let _ = stack.set_count(1);
    let name = host.hover_name(&stack);
    let namespace = item_id(&nbt).and_then(|id| id.split_once(':').map(|(ns, _)| ns.to_owned())).unwrap_or_default();
    Some(Entry { lower: name.to_lowercase(), name, namespace, stack })
}

fn item_id(nbt: &Compound) -> Option<String> {
    match nbt.get(&"id".into()) {
        Some(Tag::String(id)) => Some(id.to_string_lossy()),
        _ => None,
    }
}

/// Filtre (texte, ou `@mod`) et tri. Les types sans quantité ne s'affichent pas.
fn rebuild(state: &mut State) {
    let query = state.search.trim().to_lowercase();
    let (namespace, words): (Option<&str>, &str) = match query.strip_prefix('@') {
        Some(rest) => {
            let (ns, words) = rest.split_once(' ').unwrap_or((rest, ""));
            (Some(ns), words)
        }
        None => (None, query.as_str()),
    };
    let shown: HashSet<u32> = match state.filter {
        Filter::All => state.counts.keys().chain(&state.craftable).copied().collect(),
        Filter::InStock => state.counts.keys().copied().collect(),
        Filter::Craftable => state.craftable.clone(),
    };
    let mut view: Vec<u32> = shown
        .into_iter()
        .filter(|key| {
            let Some(entry) = state.entries.get(key) else { return false };
            namespace.is_none_or(|ns| entry.namespace.starts_with(ns))
                && words.split_whitespace().all(|word| entry.lower.contains(word))
        })
        .collect();
    let entries = &state.entries;
    let counts = &state.counts;
    let count = |key: &u32| counts.get(key).copied().unwrap_or(0);
    let name = |key: &u32| entries.get(key).map_or("", |entry| entry.lower.as_str());
    match state.sort {
        Sort::Count => view.sort_by(|a, b| count(b).cmp(&count(a)).then_with(|| name(a).cmp(name(b))).then(a.cmp(b))),
        Sort::Name => view.sort_by(|a, b| name(a).cmp(name(b)).then(a.cmp(b))),
        Sort::Mod => view.sort_by(|a, b| {
            let ns = |key: &u32| entries.get(key).map_or("", |entry| entry.namespace.as_str());
            ns(a).cmp(ns(b)).then_with(|| name(a).cmp(name(b))).then(a.cmp(b))
        }),
    }
    state.view = view;
    state.dirty = false;
}

/// Une quantité dans une case : courte, à la française (« 1,2k », « 35M »).
pub fn short_count(count: u64) -> String {
    const UNITS: [(u64, &str); 4] = [(1_000_000_000_000, "T"), (1_000_000_000, "G"), (1_000_000, "M"), (1_000, "k")];
    for (unit, suffix) in UNITS {
        if count >= unit {
            let tenths = count * 10 / unit;
            return if tenths < 100 && !tenths.is_multiple_of(10) {
                format!("{},{}{suffix}", tenths / 10, tenths % 10)
            } else {
                format!("{}{suffix}", count / unit)
            };
        }
    }
    count.to_string()
}

/// Une quantité exacte, groupée par milliers (« 12 384 »).
pub fn full_count(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_read_short_in_a_cell() {
        assert_eq!(short_count(999), "999");
        assert_eq!(short_count(1_234), "1,2k");
        assert_eq!(short_count(5_000), "5k");
        assert_eq!(short_count(12_345), "12k");
        assert_eq!(short_count(35_000_000), "35M");
        assert_eq!(full_count(12_384), "12\u{202f}384");
    }
}
