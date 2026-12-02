//! Le planificateur (spec 9.2) : un bloc avec jusqu'à 16 règles « quand … alors … », évaluées
//! une fois par seconde.
//!
//! Déclencheurs : un objet sous un seuil, au-dessus d'un seuil, un intervalle, un signal
//! redstone. Les seuils ont un écart haut et bas (10 % du seuil, au moins 1) : une règle « sous
//! 100 » se déclenche sous 100 et ne se réarme qu'à 110, pour ne pas se déclencher en boucle.
//! Actions : commander des objets (jamais si une commande du même objet est déjà en cours dans
//! le réseau), ou émettre un signal redstone tant que la règle est vraie.

use super::{Engine, OrderState, PlanId, PlanStatus};
use crate::balance::TICKS_PER_SECOND;
use crate::craft::PlanOutcome;
use crate::resource::ResourceKey;
use crate::topology::{DeviceId, DeviceKind};

/// Règles d'un planificateur.
pub const SCHEDULER_RULES: usize = 16;

/// Quand une règle se déclenche.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Trigger {
    /// Règle éteinte.
    #[default]
    Off,
    /// L'objet de la règle passe sous ce seuil.
    Below(u128),
    /// L'objet de la règle passe au-dessus de ce seuil.
    Above(u128),
    /// Toutes les N secondes.
    Every(u32),
    /// Le planificateur reçoit un signal redstone (au front montant).
    Redstone,
    /// La réserve d'énergie du réseau passe sous ce seuil, en FE.
    EnergyBelow(u128),
    /// La baie la plus chaude du réseau passe au-dessus de ce seuil, en °C.
    HeatAbove(u128),
}

/// Ce que fait une règle déclenchée.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RuleAction {
    /// Commander N objets de l'objet de la règle.
    Craft(u128),
    /// Émettre un signal redstone tant que la règle est vraie.
    #[default]
    Signal,
    /// Couper les ports qui touchent le planificateur tant que la règle est vraie.
    PortsOff,
    /// Ne faire tourner les ports qui touchent le planificateur que tant que la règle est vraie.
    PortsOn,
}

/// Une règle « quand … alors … ».
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rule {
    pub trigger: Trigger,
    /// L'objet que surveille un seuil et que commande l'action.
    pub key: Option<ResourceKey>,
    pub action: RuleAction,
}

/// L'état d'une règle entre deux évaluations.
#[derive(Clone, Copy, Debug, Default)]
struct RuleState {
    /// Un seuil franchi ne se redéclenche qu'une fois réarmé.
    armed: bool,
    /// La règle est vraie : elle tient le signal.
    active: bool,
    /// La prochaine évaluation d'un intervalle, en ticks.
    next: u64,
    /// La commande demandée, dont le plan se calcule.
    plan: Option<PlanId>,
}

/// Les règles d'un planificateur et leur état.
#[derive(Clone, Debug)]
pub struct Scheduler {
    rules: Vec<Rule>,
    state: Vec<RuleState>,
    /// Le signal redstone reçu, au dernier tick et à la dernière évaluation.
    input: bool,
    last_input: bool,
    /// Le signal émis.
    output: bool,
}

impl Default for Scheduler {
    fn default() -> Self {
        Scheduler {
            rules: vec![Rule::default(); SCHEDULER_RULES],
            state: vec![RuleState { armed: true, ..RuleState::default() }; SCHEDULER_RULES],
            input: false,
            last_input: false,
            output: false,
        }
    }
}

impl Scheduler {
    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    /// Le signal qu'il émet.
    pub fn output(&self) -> bool {
        self.output
    }

    /// La règle `index` est-elle vraie en ce moment ?
    pub fn active(&self, index: usize) -> bool {
        self.state.get(index).is_some_and(|state| state.active)
    }
}

/// L'écart d'un seuil : 10 %, au moins 1.
fn margin(threshold: u128) -> u128 {
    (threshold / 10).max(1)
}

/// Un seuil, sous (`below`) ou au-dessus : la règle devient vraie en le franchissant, et ne se
/// réarme qu'au-delà de l'écart. Vrai quand elle se déclenche.
fn threshold(entry: &mut RuleState, value: Option<u128>, threshold: u128, below: bool) -> bool {
    let Some(value) = value else { return false };
    let crossed = if below { value < threshold } else { value > threshold };
    if crossed {
        entry.active = true;
        return std::mem::replace(&mut entry.armed, false);
    }
    let rearmed = if below { value >= threshold + margin(threshold) } else { value + margin(threshold) <= threshold };
    if rearmed {
        entry.armed = true;
        entry.active = false;
    }
    false
}

impl Engine {
    /// Le planificateur de cet appareil.
    pub fn scheduler(&self, id: DeviceId) -> Option<&Scheduler> {
        self.devices.get(&id)?.scheduler.as_deref()
    }

    /// Remplace la règle `index` d'un planificateur. Elle repart armée.
    pub fn set_rule(&mut self, id: DeviceId, index: usize, rule: Rule) -> bool {
        let Some(scheduler) = self.devices.get_mut(&id).and_then(|device| device.scheduler.as_mut()) else { return false };
        if index >= SCHEDULER_RULES {
            return false;
        }
        scheduler.rules[index] = rule;
        let plan = scheduler.state[index].plan.take();
        scheduler.state[index] = RuleState { armed: true, ..RuleState::default() };
        if let Some(plan) = plan {
            self.forget_plan(plan);
        }
        true
    }

    /// Le signal redstone que reçoit un planificateur.
    pub fn set_scheduler_input(&mut self, id: DeviceId, powered: bool) {
        if let Some(scheduler) = self.devices.get_mut(&id).and_then(|device| device.scheduler.as_mut()) {
            scheduler.input = powered;
        }
    }

    /// Une fois par seconde : chaque planificateur évalue ses règles (spec 9.2).
    pub(super) fn run_schedulers(&mut self) {
        let now = self.ticks;
        if now % TICKS_PER_SECOND != 0 {
            return;
        }
        let ids: Vec<DeviceId> =
            self.devices.iter().filter(|(_, device)| device.kind == DeviceKind::Scheduler).map(|(&id, _)| id).collect();
        for id in ids {
            self.evaluate(id, now);
        }
    }

    fn evaluate(&mut self, id: DeviceId, now: u64) {
        let Some(network) = self.topology.network_index(id) else { return };
        let powered = self.devices.get(&id).is_some_and(|device| device.powered);
        let Some(scheduler) = self.devices.get(&id).and_then(|device| device.scheduler.as_deref()).cloned() else { return };
        let rising = scheduler.input && !scheduler.last_input;
        let mut state = scheduler.state.clone();
        let mut crafts: Vec<(usize, ResourceKey, u128)> = Vec::new();
        for (index, rule) in scheduler.rules.iter().enumerate() {
            let entry = &mut state[index];
            let amount = |key: Option<ResourceKey>| key.map(|key| self.available_in(network, key));
            let fired = match rule.trigger {
                Trigger::Off => {
                    entry.active = false;
                    false
                }
                Trigger::Below(value) => threshold(entry, amount(rule.key), value, true),
                Trigger::Above(value) => threshold(entry, amount(rule.key), value, false),
                Trigger::EnergyBelow(value) => threshold(entry, Some(u128::from(self.power[network].reserve)), value, true),
                Trigger::HeatAbove(value) => threshold(entry, Some(self.hottest(network)), value, false),
                Trigger::Every(seconds) => {
                    let fired = now >= entry.next;
                    if fired {
                        entry.next = now + u64::from(seconds.max(1)) * TICKS_PER_SECOND;
                    }
                    // Un intervalle tient le signal une seconde.
                    entry.active = fired;
                    fired
                }
                Trigger::Redstone => {
                    entry.active = scheduler.input;
                    rising
                }
            };
            if let (true, RuleAction::Craft(count), Some(key)) = (fired && powered, rule.action, rule.key) {
                crafts.push((index, key, count));
            }
        }
        // Les commandes demandées : le plan d'une seconde plus tôt part s'il est prêt.
        for entry in state.iter_mut() {
            let Some(plan) = entry.plan else { continue };
            match self.plan_status(plan) {
                Some(PlanStatus::Computing) => {}
                Some(PlanStatus::Done(PlanOutcome::Ready(_))) => {
                    let _ = self.launch(plan);
                    self.forget_plan(plan);
                    entry.plan = None;
                }
                _ => {
                    self.forget_plan(plan);
                    entry.plan = None;
                }
            }
        }
        for (index, key, count) in crafts {
            // Une règle ne relance pas une commande déjà en cours pour le même objet.
            let busy = self.craft.orders.values().any(|order| {
                order.target().0 == key && order.state() == OrderState::Running && self.topology.network_index(order.server().0) == Some(network)
            });
            if busy || state[index].plan.is_some() || count == 0 {
                continue;
            }
            state[index].plan = self.request_plan(id, key, count);
        }
        let output = scheduler.rules.iter().zip(&state).any(|(rule, entry)| rule.action == RuleAction::Signal && entry.active);
        // Les ports qui le touchent : coupés tant qu'une règle « couper » est vraie, ou qu'aucune
        // règle « activer » ne l'est.
        let active = |action: RuleAction| scheduler.rules.iter().zip(&state).any(|(rule, entry)| rule.action == action && entry.active);
        let has = |action: RuleAction| scheduler.rules.iter().any(|rule| rule.action == action && rule.trigger != Trigger::Off);
        let controls = has(RuleAction::PortsOff) || has(RuleAction::PortsOn);
        let paused = powered && (active(RuleAction::PortsOff) || (has(RuleAction::PortsOn) && !active(RuleAction::PortsOn)));
        if let Some(pos) = self.devices.get(&id).map(|device| device.pos) {
            for neighbor in pos.neighbors() {
                let Some(&port) = self.occupied.get(&neighbor) else { continue };
                if let Some(port) = self.devices.get_mut(&port).and_then(|device| device.port.as_mut()) {
                    // Sans règle de port, le planificateur rend la main.
                    port.paused = controls && paused;
                }
            }
        }
        if let Some(scheduler) = self.devices.get_mut(&id).and_then(|device| device.scheduler.as_mut()) {
            scheduler.state = state;
            scheduler.last_input = scheduler.input;
            scheduler.output = output && powered;
        }
    }

    /// La température de la baie la plus chaude du réseau, en °C.
    fn hottest(&self, network: usize) -> u128 {
        self.heat
            .iter()
            .filter(|(rack, _)| self.topology.network_index(**rack) == Some(network))
            .map(|(_, heat)| u128::from(heat.temperature / 10))
            .max()
            .unwrap_or(20)
    }

    /// Les règles relues d'une sauvegarde.
    pub(crate) fn restore_rules(&mut self, id: DeviceId, rules: Vec<Rule>) {
        if let Some(scheduler) = self.devices.get_mut(&id).and_then(|device| device.scheduler.as_mut()) {
            for (index, rule) in rules.into_iter().enumerate().take(SCHEDULER_RULES) {
                scheduler.rules[index] = rule;
            }
        }
    }
}
