//! L'écran du planificateur (spec 9.2) : ses 16 règles, 8 par page.
//!
//! Chaque ligne : le déclencheur (éteint, sous, au-dessus, intervalle, redstone), l'objet (un
//! clic avec un objet en main le copie, main vide le retire), la valeur (seuil ou secondes),
//! l'action (signal ou commande) et la quantité commandée, puis un voyant allumé quand la règle
//! est vraie. Les valeurs se règlent au clic : gauche +1, droit −1, avec Maj ±64, avec Ctrl ±1000.
//!
//! Les règles arrivent par le paquet `nexus:scheduler_update` à l'ouverture et après chaque
//! changement ; les voyants, par les données du menu, à chaque tick.

use std::sync::Mutex;

use mod_api::{ClientHost, DrawContext, Host, ItemStack, Screen, Tag};
use nexus_engine::{Rule, RuleAction, SCHEDULER_RULES, Trigger};

/// Le menu déclaré dans `data/nexus/horizon/menu/scheduler.json`.
pub const MENU: &str = "nexus:scheduler";
pub const BLOCK: &str = "nexus:scheduler";

const ROWS: usize = 8;
const TOP: f32 = 18.0;
const ROW: f32 = 18.0;
const WIDTH: f32 = 190.0;

/// Ce qu'on peut faire à une règle, codé dans un bouton du menu avec son numéro.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    CycleTrigger,
    /// L'objet porté devient celui de la règle ; main vide, elle n'en a plus.
    Item,
    Value(i64),
    CycleAction,
    Amount(i64),
}

const STEPS: [i64; 6] = [1, -1, 64, -64, 1_000, -1_000];

impl Op {
    pub fn id(self, rule: usize) -> i32 {
        let op = match self {
            Op::CycleTrigger => 0,
            Op::Item => 1,
            Op::Value(step) => 2 + STEPS.iter().position(|&s| s == step).unwrap_or(0) as i32,
            Op::CycleAction => 8,
            Op::Amount(step) => 9 + STEPS.iter().position(|&s| s == step).unwrap_or(0) as i32,
        };
        (op << 4) | rule as i32
    }

    pub fn from_id(id: i32) -> Option<(Op, usize)> {
        let rule = (id & 15) as usize;
        let op = match id >> 4 {
            0 => Op::CycleTrigger,
            1 => Op::Item,
            code @ 2..=7 => Op::Value(STEPS[(code - 2) as usize]),
            8 => Op::CycleAction,
            code @ 9..=14 => Op::Amount(STEPS[(code - 9) as usize]),
            _ => return None,
        };
        Some((op, rule))
    }
}

/// Applique `op` à une règle. `key` est la clé de l'objet porté, pour [`Op::Item`].
pub fn apply(rule: &mut Rule, op: Op, key: Option<nexus_engine::ResourceKey>) {
    let add = |value: u128, step: i64| if step < 0 { value.saturating_sub(step.unsigned_abs() as u128) } else { value + step as u128 };
    match op {
        Op::CycleTrigger => {
            rule.trigger = match rule.trigger {
                Trigger::Off => Trigger::Below(64),
                Trigger::Below(value) => Trigger::Above(value),
                Trigger::Above(_) => Trigger::Every(10),
                Trigger::Every(_) => Trigger::Redstone,
                Trigger::Redstone => Trigger::EnergyBelow(10_000),
                Trigger::EnergyBelow(_) => Trigger::HeatAbove(70),
                Trigger::HeatAbove(_) => Trigger::Off,
            }
        }
        Op::Item => rule.key = key,
        Op::Value(step) => {
            rule.trigger = match rule.trigger {
                Trigger::Below(value) => Trigger::Below(add(value, step)),
                Trigger::Above(value) => Trigger::Above(add(value, step)),
                Trigger::Every(seconds) => Trigger::Every(u32::try_from(add(u128::from(seconds), step).max(1)).unwrap_or(u32::MAX)),
                // L'énergie se règle par milliers de FE.
                Trigger::EnergyBelow(value) => Trigger::EnergyBelow(add(value, step * 1_000)),
                Trigger::HeatAbove(value) => Trigger::HeatAbove(add(value, step).max(21)),
                other => other,
            }
        }
        Op::CycleAction => {
            rule.action = match rule.action {
                RuleAction::Signal => RuleAction::Craft(64),
                RuleAction::Craft(_) => RuleAction::PortsOff,
                RuleAction::PortsOff => RuleAction::PortsOn,
                RuleAction::PortsOn => RuleAction::Signal,
            }
        }
        Op::Amount(step) => {
            if let RuleAction::Craft(amount) = rule.action {
                rule.action = RuleAction::Craft(add(amount, step).max(1));
            }
        }
    }
}

/// Les données du menu : un bit par règle vraie, puis le signal émis.
pub fn data(active: impl Iterator<Item = bool>, output: bool) -> Vec<i32> {
    let bits = active.take(SCHEDULER_RULES).enumerate().fold(0i32, |bits, (index, on)| bits | (i32::from(on) << index));
    vec![bits, i32::from(output)]
}

pub fn screen() -> Screen {
    let inventory_y = TOP + ROWS as f32 * ROW + 14.0;
    Screen {
        width: WIDTH,
        height: inventory_y + 82.0,
        slots: vec![None],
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

// --- Disposition d'une ligne -------------------------------------------------------------------

fn trigger_button(row: usize) -> [f32; 4] {
    [8.0, TOP + row as f32 * ROW + 2.0, 20.0, 14.0]
}

fn item_cell(row: usize) -> [f32; 4] {
    [30.0, TOP + row as f32 * ROW, 18.0, 18.0]
}

fn value_field(row: usize) -> [f32; 4] {
    [50.0, TOP + row as f32 * ROW + 2.0, 44.0, 14.0]
}

fn action_button(row: usize) -> [f32; 4] {
    [96.0, TOP + row as f32 * ROW + 2.0, 30.0, 14.0]
}

fn amount_field(row: usize) -> [f32; 4] {
    [128.0, TOP + row as f32 * ROW + 2.0, 44.0, 14.0]
}

fn light(row: usize) -> [f32; 4] {
    [175.0, TOP + row as f32 * ROW + 5.0, 8.0, 8.0]
}

fn page_button() -> [f32; 4] {
    [WIDTH - 30.0, 3.0, 22.0, 12.0]
}

fn inside([x, y, w, h]: [f32; 4], at: [f32; 2]) -> bool {
    at[0] >= x && at[0] < x + w && at[1] >= y && at[1] < y + h
}

/// Ce qu'un clic touche.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Page,
    Trigger(usize),
    Item(usize),
    Value(usize),
    Action(usize),
    Amount(usize),
}

pub fn hit(at: [f32; 2], page: usize) -> Option<Hit> {
    if inside(page_button(), at) {
        return Some(Hit::Page);
    }
    let row = (0..ROWS).find(|&row| inside([8.0, TOP + row as f32 * ROW, WIDTH - 16.0, ROW], at))?;
    let rule = page * ROWS + row;
    [
        (trigger_button(row), Hit::Trigger(rule)),
        (item_cell(row), Hit::Item(rule)),
        (value_field(row), Hit::Value(rule)),
        (action_button(row), Hit::Action(rule)),
        (amount_field(row), Hit::Amount(rule)),
    ]
    .into_iter()
    .find(|(rect, _)| inside(*rect, at))
    .map(|(_, hit)| hit)
}

/// Le pas d'un clic sur une valeur : gauche +1, droit −1, Maj ×64, Ctrl ×1000.
pub fn step(right: bool, shift: bool, control: bool) -> i64 {
    let size = if control { 1_000 } else if shift { 64 } else { 1 };
    if right { -size } else { size }
}

// --- Côté client ---------------------------------------------------------------------------------

/// Une règle telle que le client la montre.
#[derive(Clone, Debug, Default)]
pub struct RuleView {
    pub trigger: u8,
    pub value: u64,
    pub item: Option<ItemStack>,
    pub action: u8,
    pub amount: u64,
}

/// Les règles reçues et la page affichée.
#[derive(Default)]
pub struct SchedulerClient {
    state: Mutex<(Vec<RuleView>, usize)>,
}

impl SchedulerClient {
    pub fn apply(&self, host: &mut dyn ClientHost, update: crate::net::SchedulerUpdate) {
        let host: &dyn Host = &*host;
        let rules = update
            .rules
            .into_iter()
            .map(|rule| RuleView {
                trigger: rule.trigger,
                value: rule.value,
                item: rule.item.as_deref().and_then(|bytes| match Tag::from_network_bytes(bytes, None) {
                    Ok((Tag::Compound(nbt), _)) => ItemStack::from_nbt(host, &nbt),
                    _ => None,
                }),
                action: rule.action,
                amount: rule.amount,
            })
            .collect();
        self.lock().0 = rules;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, (Vec<RuleView>, usize)> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn page(&self) -> usize {
        self.lock().1
    }

    pub fn next_page(&self) {
        let mut state = self.lock();
        state.1 = (state.1 + 1) % SCHEDULER_RULES.div_ceil(ROWS);
    }

    pub fn rules(&self) -> Vec<RuleView> {
        self.lock().0.clone()
    }
}

/// Le code d'une règle pour le paquet : déclencheur, valeur, action, quantité.
pub fn codes(rule: &Rule) -> (u8, u64, u8, u64) {
    let (trigger, value) = match rule.trigger {
        Trigger::Off => (0, 0),
        Trigger::Below(value) => (1, value),
        Trigger::Above(value) => (2, value),
        Trigger::Every(seconds) => (3, u128::from(seconds)),
        Trigger::Redstone => (4, 0),
        Trigger::EnergyBelow(value) => (5, value),
        Trigger::HeatAbove(value) => (6, value),
    };
    let (action, amount) = match rule.action {
        RuleAction::Signal => (0, 0),
        RuleAction::Craft(amount) => (1, amount),
        RuleAction::PortsOff => (2, 0),
        RuleAction::PortsOn => (3, 0),
    };
    (trigger, u64::try_from(value).unwrap_or(u64::MAX), action, u64::try_from(amount).unwrap_or(u64::MAX))
}

const SLOT_DARK: u32 = 0xFF37_3737;
const SLOT_LIGHT: u32 = 0xFFFF_FFFF;
const SLOT_FILL: u32 = 0xFF8B_8B8B;
const LABEL: u32 = 0xFF40_4040;

fn button(draw: &mut dyn DrawContext, [x, y, w, h]: [f32; 4], label: &str) {
    draw.fill([x, y, w, h], SLOT_DARK);
    draw.fill([x + 1.0, y + 1.0, w - 2.0, h - 2.0], 0xFFC6_C6C6);
    let width = draw.text_width(label);
    draw.text(label, [x + (w - width) / 2.0, y + (h - 8.0) / 2.0], LABEL, false);
}

fn field(draw: &mut dyn DrawContext, [x, y, w, h]: [f32; 4], label: &str) {
    draw.fill([x, y, w, h], 0xFFA0_A0A0);
    draw.fill([x + 1.0, y + 1.0, w - 2.0, h - 2.0], 0xFF00_0000);
    let width = draw.text_width(label);
    draw.text(label, [x + w - 3.0 - width, y + 3.0], 0xFFFF_FFFF, false);
}

fn slot(draw: &mut dyn DrawContext, [x, y, ..]: [f32; 4]) {
    draw.fill([x, y, 18.0, 18.0], SLOT_FILL);
    draw.fill([x, y, 17.0, 1.0], SLOT_DARK);
    draw.fill([x, y, 1.0, 17.0], SLOT_DARK);
    draw.fill([x + 1.0, y + 17.0, 17.0, 1.0], SLOT_LIGHT);
    draw.fill([x + 17.0, y + 1.0, 1.0, 17.0], SLOT_LIGHT);
}

fn shift([x, y, w, h]: [f32; 4], origin: [f32; 2]) -> [f32; 4] {
    [origin[0] + x, origin[1] + y, w, h]
}

/// Dessine la page de règles, d'après les règles reçues et les voyants des données du menu.
pub fn draw(client: &SchedulerClient, draw: &mut dyn DrawContext, origin: [f32; 2], data: &[i32]) {
    let page = client.page();
    let rules = client.rules();
    let bits = data.first().copied().unwrap_or(0);
    button(draw, shift(page_button(), origin), &format!("{}/{}", page + 1, SCHEDULER_RULES.div_ceil(ROWS)));
    for row in 0..ROWS {
        let index = page * ROWS + row;
        let rule = rules.get(index).cloned().unwrap_or_default();
        let trigger = ["-", "<", ">", "T", "R", "E", "C"].get(usize::from(rule.trigger)).copied().unwrap_or("-");
        button(draw, shift(trigger_button(row), origin), trigger);
        let cell = shift(item_cell(row), origin);
        slot(draw, cell);
        if let Some(stack) = &rule.item {
            draw.item_stack(stack, [cell[0] + 1.0, cell[1] + 1.0], 16.0);
        }
        let value = match rule.trigger {
            1 | 2 => rule.value.to_string(),
            3 => format!("{} s", rule.value),
            5 => format!("{} kFE", rule.value / 1_000),
            6 => format!("{} °C", rule.value),
            _ => String::new(),
        };
        field(draw, shift(value_field(row), origin), &value);
        let action = ["Sig", "Cmd", "P-", "P+"].get(usize::from(rule.action)).copied().unwrap_or("Sig");
        button(draw, shift(action_button(row), origin), action);
        let amount = if rule.action == 1 { rule.amount.to_string() } else { String::new() };
        field(draw, shift(amount_field(row), origin), &amount);
        let on = bits & (1 << index) != 0;
        let [x, y, w, h] = shift(light(row), origin);
        draw.fill([x, y, w, h], SLOT_DARK);
        draw.fill([x + 1.0, y + 1.0, w - 2.0, h - 2.0], if on { 0xFF55_FF55 } else { 0xFF30_3030 });
    }
}
