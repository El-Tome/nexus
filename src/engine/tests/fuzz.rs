//! La porte du jalon 2 : zéro duplication ni perte d'objet en fuzzing, autocraft compris.
//!
//! Un réseau complet (baie avec calcul et stockage, lecteur, fabricateurs, automate devant une
//! machine simulée, ports d'entrée et de sortie, planificateur, PC) subit des milliers d'actions
//! tirées au hasard : commandes lancées et annulées, appareils cassés et reposés, câble coupé,
//! énergie coupée, supports retirés, sauvegarde relue en pleine commande, équilibrage changé.
//! Après chaque action, le monde se compte :
//!
//! moteur + coffres + machine = départ + transformations − ce qui est sorti du jeu,
//!
//! où les transformations sont les crafts des fabricateurs et ceux de la machine, et où ce qui
//! sort du jeu est ce que la couche de jeu ferait tomber au sol (supports et serveurs d'un
//! appareil cassé, objets en vrac d'une baie cassée). Le même scénario tourne aussi avec les
//! calculs sur des threads.

mod common;

use std::collections::BTreeMap;

use common::*;
use nexus_engine::{
    Balance, CableKind, Compute, DeviceKind, Engine, ExternalId, Externals, FilterRule, MatchMode, Medium,
    MediumFamily, Part, PortFilter, Pos, Processor, Program, ProgramKind, RamStick, ResourceKey, Rule, RuleAction,
    ServerKind, Side, Tier, Trigger,
};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

const LOG: ResourceKey = ResourceKey(10);
const PLANK: ResourceKey = ResourceKey(11);
const STICK: ResourceKey = ResourceKey(12);
const CHEST_ITEM: ResourceKey = ResourceKey(13);
const ORE: ResourceKey = ResourceKey(20);
const INGOT: ResourceKey = ResourceKey(21);
const SEED: ResourceKey = ResourceKey(22);
const SAPLING: ResourceKey = ResourceKey(23);
const KEYS: [ResourceKey; 8] = [LOG, PLANK, STICK, CHEST_ITEM, ORE, INGOT, SEED, SAPLING];

const IN_CHEST: ExternalId = ExternalId(1);
const OUT_CHEST: ExternalId = ExternalId(2);
const PUSH: ExternalId = ExternalId(100);
const PULL: ExternalId = ExternalId(101);

type Counts = BTreeMap<ResourceKey, i128>;

fn add(counts: &mut Counts, key: ResourceKey, amount: i128) {
    *counts.entry(key).or_insert(0) += amount;
}

/// Une machine d'un autre mod : elle transforme un objet de son entrée par tick et tient le
/// compte de ses transformations.
#[derive(Default)]
struct Machine {
    input: BTreeMap<ResourceKey, u128>,
    output: BTreeMap<ResourceKey, u128>,
    seed: u64,
    /// Ses transformations : + ce qu'elle a produit, − ce qu'elle a consommé.
    transformed: Counts,
    /// Ce que l'automate y a poussé et en a repris.
    pushed: Counts,
    pulled: Counts,
}

impl Machine {
    fn step(&mut self) {
        let Some((&key, _)) = self.input.iter().find(|(_, amount)| **amount > 0) else { return };
        let (out, chance) = match key {
            ORE => (INGOT, 100),
            SEED => (SAPLING, 50),
            _ => return,
        };
        *self.input.get_mut(&key).unwrap() -= 1;
        self.input.retain(|_, amount| *amount > 0);
        add(&mut self.transformed, key, -1);
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        if self.seed % 100 < chance {
            *self.output.entry(out).or_insert(0) += 1;
            add(&mut self.transformed, out, 1);
        }
    }
}

struct World {
    chests: Chests,
    machine: Machine,
}

impl Externals for World {
    fn available(&mut self, inventory: ExternalId, key: ResourceKey, max: u128) -> u128 {
        match inventory {
            PULL => (self.machine.input.get(&key).copied().unwrap_or(0) + self.machine.output.get(&key).copied().unwrap_or(0)).min(max),
            PUSH => 0,
            _ => self.chests.available(inventory, key, max),
        }
    }

    fn space(&mut self, inventory: ExternalId, key: ResourceKey, max: u128) -> u128 {
        match inventory {
            PUSH => 64u128.saturating_sub(self.machine.input.values().sum::<u128>()).min(max),
            PULL => 0,
            _ => self.chests.space(inventory, key, max),
        }
    }

    fn take(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128 {
        if inventory != PULL {
            return self.chests.take(inventory, key, amount);
        }
        let out = self.machine.output.entry(key).or_insert(0);
        let taken = (*out).min(amount);
        *out -= taken;
        self.machine.output.retain(|_, amount| *amount > 0);
        add(&mut self.machine.pulled, key, taken as i128);
        taken
    }

    fn put(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128 {
        if inventory != PUSH {
            return self.chests.put(inventory, key, amount);
        }
        let accepted = self.space(PUSH, key, amount);
        *self.machine.input.entry(key).or_insert(0) += accepted;
        add(&mut self.machine.pushed, key, accepted as i128);
        accepted
    }

    fn offered(&mut self, inventory: ExternalId, filter: &PortFilter) -> Vec<(ResourceKey, u128)> {
        if inventory == PULL {
            let mut all = self.machine.input.clone();
            for (&key, &amount) in &self.machine.output {
                *all.entry(key).or_insert(0) += amount;
            }
            return all.into_iter().collect();
        }
        self.chests.offered(inventory, filter)
    }
}

/// Les objets du moteur : supports en place, commandes et lots.
fn engine_items(engine: &Engine) -> Counts {
    let mut counts = Counts::new();
    for (key, amount) in engine.order_items() {
        add(&mut counts, key, amount as i128);
    }
    for (_, device) in engine.devices() {
        for medium in device.slots().iter().flatten() {
            for (key, amount) in medium.contents() {
                add(&mut counts, key, amount as i128);
            }
        }
    }
    counts
}

fn programs() -> (Vec<Program>, Vec<Program>) {
    let craft = |inputs: &[(ResourceKey, u128)], output: (ResourceKey, u128)| {
        Program::new(ProgramKind::Craft, inputs.iter().copied(), [output]).unwrap()
    };
    let crafts = vec![
        craft(&[(LOG, 1)], (PLANK, 4)),
        craft(&[(PLANK, 2)], (STICK, 4)),
        craft(&[(PLANK, 8)], (CHEST_ITEM, 1)),
    ];
    let machines = vec![
        Program::new(ProgramKind::Processing, [(ORE, 1)], [(INGOT, 1)]).unwrap(),
        Program::new(ProgramKind::Processing, [(SEED, 1)], [(SAPLING, 1)]).unwrap().with_chance(500_000),
    ];
    (crafts, machines)
}

struct Fuzz {
    rng: Rng,
    engine: Engine,
    world: World,
    /// Ce qui est sorti du jeu (supports, serveurs, objets en vrac d'appareils cassés).
    gone: Counts,
    start: Counts,
    seed: u64,
    /// Le compte des crafts des moteurs d'avant chaque sauvegarde relue : celui d'un moteur ne
    /// vaut que pour sa session.
    crafted_before: Counts,
    /// Ticks passés avec la baie en pause par la chaleur.
    hot: u64,
}

const RACK: Pos = Pos { x: 0, y: 0, z: 0 };
const UPS: Pos = Pos { x: 1, y: 0, z: 0 };
const PC: Pos = Pos { x: 2, y: 0, z: 0 };
const AUTOMATE: Pos = Pos { x: 3, y: 0, z: 0 };
const IMPORT: Pos = Pos { x: 4, y: 0, z: 0 };
const EXPORT: Pos = Pos { x: 5, y: 0, z: 0 };
const SCHEDULER: Pos = Pos { x: 6, y: 0, z: 0 };
const DRIVE: Pos = Pos { x: 7, y: 0, z: 0 };
/// Une colonne de fabricateurs au-dessus du PC, reliés par du cuivre (coupé au hasard).
const CABLE: Pos = Pos { x: 2, y: 1, z: 0 };
const FABRICATORS: [Pos; 2] = [Pos { x: 2, y: 2, z: 0 }, Pos { x: 2, y: 3, z: 0 }];

impl Fuzz {
    fn new(seed: u64, compute: Compute) -> Fuzz {
        let mut engine = Engine::new(Balance::default());
        engine.set_compute(compute);
        let mut world = World { chests: Chests::default(), machine: Machine { seed, ..Machine::default() } };
        world.chests.items.insert((IN_CHEST, LOG), 60);
        world.chests.items.insert((IN_CHEST, ORE), 30);
        world.chests.items.insert((IN_CHEST, SEED), 40);
        world.chests.limit.insert(OUT_CHEST, 24);
        let mut fuzz = Fuzz { rng: Rng(seed), engine, world, gone: Counts::new(), start: Counts::new(), seed, crafted_before: Counts::new(), hot: 0 };
        fuzz.build_rack();
        fuzz.engine.place_device(UPS, DeviceKind::CreativeUps).unwrap();
        fuzz.engine.place_device(PC, DeviceKind::Pc).unwrap();
        fuzz.place_automate();
        let import = fuzz.engine.place_port(IMPORT, DeviceKind::ImportPort(Tier::Two), Side::Up).unwrap();
        fuzz.engine.set_port_target(import, Some(IN_CHEST));
        fuzz.place_export();
        let scheduler = fuzz.engine.place_device(SCHEDULER, DeviceKind::Scheduler).unwrap();
        fuzz.engine.set_rule(scheduler, 0, Rule { trigger: Trigger::Below(20), key: Some(PLANK), action: RuleAction::Craft(16) });
        let drive = fuzz.engine.place_device(DRIVE, DeviceKind::DesktopDrive).unwrap();
        fuzz.engine.insert_medium(drive, 0, Medium::new(MediumFamily::Cd, Tier::One)).unwrap();
        fuzz.engine.place_cable(CABLE, CableKind::Copper(Tier::One)).unwrap();
        for pos in FABRICATORS {
            fuzz.place_fabricator(pos);
        }
        fuzz.start = fuzz.total();
        fuzz
    }

    fn build_rack(&mut self) {
        let rack = self.engine.place_device(RACK, DeviceKind::Rack).unwrap();
        let parts = vec![Some(Part::Processor(Processor::Standard)), None, Some(Part::Ram(RamStick::Gb2)), None, None, None];
        self.engine.insert_compute_server(rack, 0, parts).unwrap();
        let disk = Medium::new(MediumFamily::HardDrive, Tier::One);
        self.engine.insert_server(rack, 1, ServerKind::Storage, vec![Some(disk)]).unwrap();
    }

    fn place_fabricator(&mut self, pos: Pos) {
        let Ok(fabricator) = self.engine.place_device(pos, DeviceKind::Fabricator(Tier::Two)) else { return };
        for (index, program) in programs().0.into_iter().enumerate() {
            self.engine.insert_program(fabricator, index, program).unwrap();
        }
    }

    fn place_automate(&mut self) {
        let Ok(automate) = self.engine.place_port(AUTOMATE, DeviceKind::Automate, Side::North) else { return };
        for (index, program) in programs().1.into_iter().enumerate() {
            self.engine.insert_program(automate, index, program).unwrap();
        }
        self.engine.set_automate_targets(automate, Some(PUSH), Some(PULL));
    }

    fn place_export(&mut self) {
        let Ok(export) = self.engine.place_port(EXPORT, DeviceKind::ExportPort(Tier::One), Side::Up) else { return };
        let filter = PortFilter::new(true, [Some(FilterRule { key: STICK, mode: MatchMode::Exact })]);
        self.engine.set_port(export, Side::Up, filter);
        self.engine.set_port_target(export, Some(OUT_CHEST));
        self.engine.set_port_auto_order(export, true);
    }

    /// Moteur + coffres + machine.
    fn total(&self) -> Counts {
        let mut counts = engine_items(&self.engine);
        for (&(_, key), &amount) in &self.world.chests.items {
            add(&mut counts, key, amount as i128);
        }
        for (&key, &amount) in self.world.machine.input.iter().chain(&self.world.machine.output) {
            add(&mut counts, key, amount as i128);
        }
        counts
    }

    /// Départ + crafts des fabricateurs + transformations de la machine − ce qui est sorti.
    /// Le compte du moteur mêle les crafts des fabricateurs et les échanges avec la machine
    /// (poussé = consommé, repris = produit) : on retire ces échanges.
    fn expected(&self) -> Counts {
        let mut counts = self.start.clone();
        for (&key, &amount) in &self.crafted_before {
            add(&mut counts, key, amount);
        }
        for (&key, crafted) in self.engine.crafted() {
            add(&mut counts, key, crafted.produced as i128 - crafted.consumed as i128);
        }
        for (&key, &amount) in &self.world.machine.pulled {
            add(&mut counts, key, -amount);
        }
        for (&key, &amount) in &self.world.machine.pushed {
            add(&mut counts, key, amount);
        }
        for (&key, &amount) in &self.world.machine.transformed {
            add(&mut counts, key, amount);
        }
        for (&key, &amount) in &self.gone {
            add(&mut counts, key, -amount);
        }
        counts
    }

    fn check(&self, step: u32, action: &str) {
        let clean = |counts: Counts| counts.into_iter().filter(|(_, amount)| *amount != 0).collect::<Counts>();
        let total = clean(self.total());
        assert!(total.values().all(|&amount| amount >= 0), "graine {}, étape {step} ({action}) : quantité négative {total:?}", self.seed);
        assert_eq!(total, clean(self.expected()), "graine {}, étape {step} ({action})", self.seed);
    }

    fn remove(&mut self, pos: Pos) {
        let Some(id) = self.engine.device_at(pos) else { return };
        let removed = self.engine.remove_device(id).unwrap();
        for medium in &removed.media {
            for (key, amount) in medium.contents() {
                add(&mut self.gone, key, amount as i128);
            }
        }
        for server in &removed.servers {
            for medium in server.media.iter().flatten() {
                for (key, amount) in medium.contents() {
                    add(&mut self.gone, key, amount as i128);
                }
            }
        }
        for (key, amount) in removed.loose {
            add(&mut self.gone, key, amount as i128);
        }
    }

    fn tick(&mut self, ticks: u64) {
        for _ in 0..ticks {
            self.engine.tick(&mut self.world);
            self.world.machine.step();
            let rack = self.engine.device_at(RACK).and_then(|id| self.engine.device(id));
            self.hot += u64::from(rack.is_some_and(|rack| rack.overheated()));
        }
    }

    fn act(&mut self, step: u32) -> &'static str {
        match self.rng.below(16) {
            0..=3 => {
                let key = [PLANK, STICK, CHEST_ITEM, INGOT, SAPLING][self.rng.below(5) as usize];
                let count = 1 + u128::from(self.rng.below(24));
                if let Some(pc) = self.engine.device_at(PC)
                    && let Some(plan) = self.engine.request_plan(pc, key, count)
                {
                    if self.engine.compute() != Compute::Inline {
                        self.engine.wait_for_plans();
                    }
                    let _ = self.engine.launch(plan);
                    self.engine.forget_plan(plan);
                }
                "commande"
            }
            4 => {
                let orders: Vec<_> = self.engine.orders().map(|(id, _)| id).collect();
                if !orders.is_empty() {
                    let id = orders[self.rng.below(orders.len() as u64) as usize];
                    self.engine.cancel_order(id);
                    self.engine.continue_order(id);
                }
                "annulation"
            }
            5 => {
                let pos = FABRICATORS[self.rng.below(2) as usize];
                if self.engine.device_at(pos).is_some() {
                    self.remove(pos);
                } else {
                    self.place_fabricator(pos);
                }
                "fabricateur"
            }
            6 => {
                if self.engine.device_at(AUTOMATE).is_some() {
                    self.remove(AUTOMATE);
                } else {
                    self.place_automate();
                }
                "automate"
            }
            7 => {
                if self.engine.cable(CABLE).is_some() {
                    self.engine.remove_cable(CABLE);
                } else {
                    let _ = self.engine.place_cable(CABLE, CableKind::Copper(Tier::One));
                }
                "câble"
            }
            8 => {
                if self.engine.device_at(UPS).is_some() {
                    self.remove(UPS);
                } else {
                    let _ = self.engine.place_device(UPS, DeviceKind::CreativeUps);
                }
                "énergie"
            }
            9 if step % 7 == 0 => {
                // La baie part avec ses commandes, puis revient vide.
                self.remove(RACK);
                self.build_rack();
                "baie"
            }
            10 => {
                // Sauvegarde relue en pleine commande ; la couche de jeu redonne leurs cibles aux
                // ports et aux automates.
                let state = self.engine.state();
                let compute = self.engine.compute();
                let mut engine = Engine::from_state(Balance::default(), state).expect("sauvegarde cohérente");
                engine.set_compute(compute);
                if let Some(automate) = engine.device_at(AUTOMATE) {
                    engine.set_automate_targets(automate, Some(PUSH), Some(PULL));
                }
                for (pos, target) in [(IMPORT, IN_CHEST), (EXPORT, OUT_CHEST)] {
                    if let Some(port) = engine.device_at(pos) {
                        engine.set_port_target(port, Some(target));
                    }
                }
                for (&key, crafted) in self.engine.crafted() {
                    add(&mut self.crafted_before, key, crafted.produced as i128 - crafted.consumed as i128);
                }
                self.engine = engine;
                "sauvegarde"
            }
            11 => {
                // Le lecteur rend son CD, ou en reçoit un neuf.
                if let Some(drive) = self.engine.device_at(DRIVE) {
                    match self.engine.take_medium(drive, 0) {
                        Some(medium) => {
                            for (key, amount) in medium.contents() {
                                add(&mut self.gone, key, amount as i128);
                            }
                        }
                        None => {
                            let _ = self.engine.insert_medium(drive, 0, Medium::new(MediumFamily::Cd, Tier::One));
                        }
                    }
                }
                "support"
            }
            12 => {
                // Le coffre de sortie se vide ; le coffre d'entrée reçoit de quoi faire.
                for key in KEYS {
                    let amount = self.world.chests.amount(OUT_CHEST, key);
                    self.world.chests.items.remove(&(OUT_CHEST, key));
                    add(&mut self.gone, key, amount as i128);
                }
                let key = [LOG, ORE, SEED][self.rng.below(3) as usize];
                let amount = 1 + self.rng.below(16) as i128;
                *self.world.chests.items.entry((IN_CHEST, key)).or_insert(0) += amount as u128;
                add(&mut self.gone, key, -amount);
                "coffres"
            }
            13 => {
                let mut balance = Balance::default();
                balance.fabricator_machines[1].speed = 1 + self.rng.below(8);
                balance.media[MediumFamily::HardDrive.index()][0].capacity = 64 + u128::from(self.rng.below(512));
                // Une chaleur renforcée met la baie en pause de temps en temps.
                balance.heat_multiplier = 1 + self.rng.below(300) as u32;
                self.engine.set_balance(balance);
                "équilibrage"
            }
            _ => "attente",
        }
    }
}

fn scenario(seed: u64, steps: u32, compute: Compute) {
    let mut fuzz = Fuzz::new(seed, compute);
    fuzz.check(0, "départ");
    for step in 1..=steps {
        let action = fuzz.act(step);
        fuzz.check(step, action);
        let ticks = 1 + fuzz.rng.below(40);
        fuzz.tick(ticks);
        fuzz.check(step, action);
    }
    // À la fin, tout se pose : plus de commande qui garde quelque chose sans raison.
    if fuzz.engine.device_at(UPS).is_none() {
        let _ = fuzz.engine.place_device(UPS, DeviceKind::CreativeUps);
    }
    let orders: Vec<_> = fuzz.engine.orders().map(|(id, _)| id).collect();
    for id in orders {
        fuzz.engine.cancel_order(id);
    }
    fuzz.tick(400);
    fuzz.check(steps + 1, "fin");
    let crafted = !fuzz.crafted_before.is_empty() || fuzz.engine.crafted().values().any(|crafted| crafted.produced > 0);
    if std::env::var_os("NEXUS_FUZZ_STATS").is_some() {
        let mut made = fuzz.crafted_before.clone();
        for (&key, crafted) in fuzz.engine.crafted() {
            add(&mut made, key, crafted.produced as i128 - crafted.consumed as i128);
        }
        eprintln!(
            "graine {seed} : crafts nets {made:?}, poussé {:?}, repris {:?}, machine {:?}, baie en surchauffe {} ticks",
            fuzz.world.machine.pushed, fuzz.world.machine.pulled, fuzz.world.machine.transformed, fuzz.hot
        );
    }
    assert!(crafted, "graine {seed} : des crafts ont eu lieu");
}

#[test]
fn nothing_is_created_or_lost_with_autocraft_inline() {
    for seed in 1..=64u64 {
        scenario(seed * 0x9E37_79B9 + 7, 400, Compute::Inline);
    }
}

#[test]
fn nothing_is_created_or_lost_with_autocraft_on_threads() {
    for seed in 1..=12u64 {
        scenario(seed * 0x2545_F491 + 3, 300, Compute::Threads { topology: 1, flow: 1 });
    }
}
