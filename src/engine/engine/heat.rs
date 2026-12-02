//! La chaleur des baies (spec 3) : elle ralentit puis met en pause, sans aucun dégât.
//!
//! Chaque seconde, une baie compte ce que produisent ses composants actifs : les supports
//! qu'un transfert a lus ou écrits pendant la seconde, et ses processeurs au prorata des cœurs
//! qui ont travaillé. Elle dissipe une part à l'air libre, plus ce qu'apportent les modules des
//! échangeurs alimentés qui la touchent. La température va vers 20 °C + (production −
//! dissipation), d'un quart de l'écart par seconde.
//!
//! De 70 à 90 °C, ses serveurs ralentissent jusqu'à 50 % (cadence des cœurs, débit des supports).
//! À 90 °C, ils se mettent en pause jusqu'au retour sous 80 °C : la baie est alors traitée comme
//! une baie sans énergie, que le moteur sait déjà mettre en pause sans rien perdre.
//!
//! Toutes les valeurs sont en dixièmes de °C.

use super::Engine;
use crate::balance::{Balance, TICKS_PER_SECOND};
use crate::topology::{DeviceId, DeviceKind};

/// Les places de modules d'un échangeur.
pub const EXCHANGER_MODULES: usize = 4;

/// 20 °C : la température d'une baie au repos.
pub const ROOM_TEMPERATURE: u64 = 200;
/// Les serveurs ralentissent au-dessus de 70 °C…
pub const SLOW_FROM: u64 = 700;
/// … se mettent en pause à 90 °C…
pub const PAUSE_AT: u64 = 900;
/// … et reprennent sous 80 °C.
pub const RESUME_BELOW: u64 = 800;

/// Un module d'échangeur (spec 3.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Cooler {
    Fan,
    Radiator,
    /// Ventirad.
    CpuCooler,
    /// Sans effet seul ; le watercooling n'agit qu'avec elle.
    Pump,
    Watercooling,
}

impl Cooler {
    pub const ALL: [Cooler; 5] = [Cooler::Fan, Cooler::Radiator, Cooler::CpuCooler, Cooler::Pump, Cooler::Watercooling];

    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Ce que dissipent ces modules, ensemble.
pub fn cooling(balance: &Balance, coolers: &[Option<Cooler>]) -> u64 {
    let pump = coolers.contains(&Some(Cooler::Pump));
    coolers
        .iter()
        .flatten()
        .filter(|&&cooler| cooler != Cooler::Watercooling || pump)
        .map(|cooler| balance.cooler_cooling[cooler.index()])
        .sum()
}

/// L'état thermique d'une baie, revu chaque seconde.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RackHeat {
    /// Température, en dixièmes de °C.
    pub temperature: u64,
    /// Chaleur produite à la dernière seconde.
    pub produced: u64,
    /// Chaleur dissipée à la dernière seconde (air libre et échangeurs).
    pub dissipated: u64,
    /// Ses serveurs sont en pause (90 °C atteints, pas encore redescendue sous 80 °C).
    pub paused: bool,
    /// La vitesse de ses serveurs, en pourcentage.
    pub speed: u64,
}

impl Default for RackHeat {
    fn default() -> Self {
        RackHeat { temperature: ROOM_TEMPERATURE, produced: 0, dissipated: 0, paused: false, speed: 100 }
    }
}

impl RackHeat {
    /// La température suit la cible d'un quart de l'écart (au moins un dixième), puis les effets.
    fn step(&mut self, target: u64) {
        let gap = target.abs_diff(self.temperature);
        let step = (gap / 4).max(gap.min(1));
        self.temperature = if target > self.temperature { self.temperature + step } else { self.temperature - step };
        if self.temperature >= PAUSE_AT {
            self.paused = true;
        } else if self.temperature < RESUME_BELOW {
            self.paused = false;
        }
        self.speed = 100 - (self.temperature.saturating_sub(SLOW_FROM).min(PAUSE_AT - SLOW_FROM) * 50 / (PAUSE_AT - SLOW_FROM));
    }
}

impl Engine {
    /// L'état thermique des baies du réseau de cet appareil.
    pub fn network_heat(&self, id: DeviceId) -> Vec<RackHeat> {
        let Some(network) = self.topology.network_index(id) else { return Vec::new() };
        self.heat.iter().filter(|(rack, _)| self.topology.network_index(**rack) == Some(network)).map(|(_, heat)| *heat).collect()
    }

    /// L'état thermique d'une baie.
    pub fn rack_heat(&self, id: DeviceId) -> Option<RackHeat> {
        self.heat.get(&id).copied()
    }

    /// La baie que refroidit cet échangeur : la première qu'il touche (bas, haut, nord, sud,
    /// ouest, est). Un échangeur ne refroidit qu'une baie ; une baie peut en avoir plusieurs.
    pub fn exchanger_rack(&self, id: DeviceId) -> Option<DeviceId> {
        let device = self.devices.get(&id).filter(|device| device.kind == DeviceKind::Exchanger)?;
        device.pos.neighbors().into_iter().find_map(|pos| {
            let neighbor = self.occupied.get(&pos).copied()?;
            self.heat.contains_key(&neighbor).then_some(neighbor)
        })
    }

    /// Pose ou retire un module d'échangeur. Faux si la place n'existe pas.
    pub fn set_cooler(&mut self, id: DeviceId, index: usize, cooler: Option<Cooler>) -> bool {
        let balance = &self.balance;
        let Some(device) = self.devices.get_mut(&id) else { return false };
        if index >= device.coolers.len() {
            return false;
        }
        let before = device.idle_power(balance);
        device.coolers[index] = cooler;
        let after = device.idle_power(balance);
        let order = device.kind.pause_order();
        // La consommation de l'échangeur suit ses modules.
        if let Some((network, _)) = self.topology.place_of(id)
            && let Some(class) = self.power[network].classes.iter_mut().find(|(class, _)| *class == order)
        {
            class.1 = class.1 - before + after;
        }
        true
    }

    /// Une fois par seconde : la chaleur de chaque baie, et ses effets.
    pub(super) fn run_heat(&mut self) {
        if !self.ticks.is_multiple_of(TICKS_PER_SECOND) || self.heat.is_empty() {
            return;
        }
        let enabled = self.balance.heat_enabled > 0;
        let cores = if enabled { self.core_heat() } else { Default::default() };
        let busy_cores = self.active_core_counts();
        let racks: Vec<DeviceId> = self.heat.keys().copied().collect();
        let mut changed = Vec::new();
        let mut bills = Vec::new();
        for rack in racks {
            let Some(device) = self.devices.get_mut(&rack) else { continue };
            let active = std::mem::take(&mut device.active_media);
            // La consommation en activité (spec 13) : par support lu ou écrit, par cœur au
            // travail, payée pour la seconde écoulée.
            let media = (0..64).filter(|bit| active & (1 << bit) != 0 && device.slots.get(*bit).is_some_and(Option::is_some)).count() as u64;
            let per_tick = media * self.balance.active_medium_power + busy_cores.get(&rack).copied().unwrap_or(0) * self.balance.active_core_power;
            if per_tick > 0 {
                bills.push((rack, per_tick * TICKS_PER_SECOND));
            }
            let device = self.devices.get(&rack).expect("vu à l'instant");
            let mut state = self.heat[&rack];
            if !enabled {
                state = RackHeat::default();
            } else {
                let media: u64 = (0..64)
                    .filter(|bit| active & (1 << bit) != 0)
                    .filter_map(|bit| device.slots.get(bit).and_then(Option::as_ref))
                    .map(|medium| self.balance.heat_media[medium.family().index()])
                    .sum();
                let produced = (media + cores.get(&rack).copied().unwrap_or(0)) * u64::from(self.balance.heat_multiplier);
                let dissipated = self.balance.heat_air + self.exchangers_of(rack);
                state.produced = produced;
                state.dissipated = dissipated;
                state.step(ROOM_TEMPERATURE + produced.saturating_sub(dissipated));
            }
            if state.paused != self.heat[&rack].paused {
                changed.push((rack, state.paused));
            }
            self.heat.insert(rack, state);
        }
        self.heat_slowed = self.heat.values().any(|state| state.speed < 100);
        for (rack, bill) in bills {
            if let Some(network) = self.topology.network_index(rack) {
                self.draw_from(network, bill);
            }
        }
        for (rack, paused) in changed {
            self.set_overheated(rack, paused);
        }
    }

    /// Ce que dissipent les échangeurs alimentés qui refroidissent cette baie.
    fn exchangers_of(&self, rack: DeviceId) -> u64 {
        let Some(pos) = self.devices.get(&rack).map(|device| device.pos) else { return 0 };
        pos.neighbors()
            .into_iter()
            .filter_map(|pos| self.occupied.get(&pos).copied())
            .filter(|&id| self.exchanger_rack(id) == Some(rack))
            .filter_map(|id| self.devices.get(&id).filter(|device| device.powered))
            .map(|device| cooling(&self.balance, &device.coolers))
            .sum()
    }

    /// Une baie entre en pause par la chaleur, ou en sort : elle compte comme sans énergie, puis
    /// reprend selon l'énergie de son réseau.
    fn set_overheated(&mut self, rack: DeviceId, paused: bool) {
        let cutoff = self.topology.place_of(rack).and_then(|(network, _)| self.power.get(network)).and_then(|power| power.cutoff);
        let Some(device) = self.devices.get_mut(&rack) else { return };
        device.overheated = paused;
        let kind = device.kind;
        device.powered = !paused && cutoff.is_some_and(|cutoff| cutoff.is_none_or(|cut| kind.pause_order() > cut));
    }

    /// La vitesse des serveurs de cette baie, en pourcentage (100 hors baie).
    pub(super) fn heat_speed(&self, rack: DeviceId) -> u64 {
        if !self.heat_slowed {
            return 100;
        }
        self.heat.get(&rack).map_or(100, |state| state.speed)
    }
}
