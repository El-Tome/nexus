//! L'automate (spec 7.5) et les crafts à probabilité (spec 7.3), avec une machine simulée : elle
//! transforme ce qu'on lui pousse, un objet par tick, et rend ses résultats par toutes ses faces.

mod common;

use std::collections::BTreeMap;

use common::*;
use nexus_engine::{
    Balance, CERTAIN, DeviceId, DeviceKind, Engine, ExternalId, Externals, LaunchError, Medium, MediumFamily, OrderId,
    Part, PortFilter, Processor, Program, ProgramKind, RamStick, ResourceKey, ServerKind, Stall, Tier,
};

const ORE: ResourceKey = ResourceKey(20);
const INGOT: ResourceKey = ResourceKey(21);
const SEED: ResourceKey = ResourceKey(22);
const SAPLING: ResourceKey = ResourceKey(23);
const BUCKET: ResourceKey = ResourceKey(24);
const DIRT_BLOCK: ResourceKey = ResourceKey(25);

/// Où l'automate pousse, d'où il reprend.
const PUSH: ExternalId = ExternalId(100);
const PULL: ExternalId = ExternalId(101);

/// Une machine d'un autre mod : une entrée et une sortie. Chaque tick, elle transforme un objet
/// de son entrée selon sa recette ; un essai incertain réussit selon son générateur.
#[derive(Default)]
struct Machine {
    input: BTreeMap<ResourceKey, u128>,
    output: BTreeMap<ResourceKey, u128>,
    /// (entrée, sortie, chance en pourcent).
    recipes: Vec<(ResourceKey, ResourceKey, u64)>,
    seed: u64,
    /// Ce qui y était avant, et qui n'est pas à nous.
    foreign: BTreeMap<ResourceKey, u128>,
}

impl Machine {
    fn step(&mut self) {
        let Some((&key, _)) = self.input.iter().find(|(_, amount)| **amount > 0) else { return };
        let Some(&(_, out, chance)) = self.recipes.iter().find(|(input, ..)| *input == key) else { return };
        *self.input.get_mut(&key).unwrap() -= 1;
        self.input.retain(|_, amount| *amount > 0);
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        if self.seed % 100 < chance {
            *self.output.entry(out).or_insert(0) += 1;
        }
    }

    fn total(&self) -> BTreeMap<ResourceKey, u128> {
        let mut all = self.input.clone();
        for (&key, &amount) in self.output.iter().chain(&self.foreign) {
            *all.entry(key).or_insert(0) += amount;
        }
        all
    }
}

/// Les inventaires du monde : des coffres, et la machine derrière l'automate.
struct World {
    chests: Chests,
    machine: Machine,
}

impl Externals for World {
    fn available(&mut self, inventory: ExternalId, key: ResourceKey, max: u128) -> u128 {
        match inventory {
            PULL => {
                let own = self.machine.input.get(&key).copied().unwrap_or(0) + self.machine.output.get(&key).copied().unwrap_or(0);
                (own + self.machine.foreign.get(&key).copied().unwrap_or(0)).min(max)
            }
            PUSH => 0,
            _ => self.chests.available(inventory, key, max),
        }
    }

    fn space(&mut self, inventory: ExternalId, key: ResourceKey, max: u128) -> u128 {
        match inventory {
            // 64 au plus dans l'entrée.
            PUSH => 64u128.saturating_sub(self.machine.input.values().sum::<u128>()).min(max),
            PULL => 0,
            _ => self.chests.space(inventory, key, max),
        }
    }

    fn take(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128 {
        if inventory != PULL {
            return self.chests.take(inventory, key, amount);
        }
        // La sortie d'abord ; l'entrée n'est pas reprise.
        let out = self.machine.output.entry(key).or_insert(0);
        let taken = (*out).min(amount);
        *out -= taken;
        self.machine.output.retain(|_, amount| *amount > 0);
        taken
    }

    fn put(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128 {
        if inventory != PUSH {
            return self.chests.put(inventory, key, amount);
        }
        let accepted = self.space(PUSH, key, amount);
        *self.machine.input.entry(key).or_insert(0) += accepted;
        accepted
    }

    fn offered(&mut self, inventory: ExternalId, filter: &PortFilter) -> Vec<(ResourceKey, u128)> {
        if inventory == PULL {
            return self.machine.total().into_iter().collect();
        }
        self.chests.offered(inventory, filter)
    }
}

fn processing(input: (ResourceKey, u128), output: (ResourceKey, u128)) -> Program {
    Program::new(ProgramKind::Processing, [input], [output]).unwrap()
}

fn craft(inputs: &[(ResourceKey, u128)], output: (ResourceKey, u128)) -> Program {
    Program::new(ProgramKind::Craft, inputs.iter().copied(), [output]).unwrap()
}

/// Une baie (calcul et disque), un onduleur créatif, un automate (minerai → lingot, et graine →
/// pousse à 50 %), un fabricateur (3 lingots → seau), un PC.
struct Base {
    engine: Engine,
    world: World,
    automate: DeviceId,
    pc: DeviceId,
}

fn base(items: &[(ResourceKey, u128)], chance: u64) -> Base {
    let mut engine = Engine::new(Balance::default());
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    engine.place_device(at(1), DeviceKind::CreativeUps).unwrap();
    let automate = engine.place_device(at(2), DeviceKind::Automate).unwrap();
    let fabricator = engine.place_device(at(3), DeviceKind::Fabricator(Tier::Three)).unwrap();
    let pc = engine.place_device(at(4), DeviceKind::Pc).unwrap();
    let parts = vec![Some(Part::Processor(Processor::Standard)), None, Some(Part::Ram(RamStick::Gb2)), None, None, None];
    engine.insert_compute_server(rack, 0, parts).unwrap();
    let disk = Medium::with_contents(MediumFamily::HardDrive, Tier::One, items.iter().copied());
    engine.insert_server(rack, 1, ServerKind::Storage, vec![Some(disk)]).unwrap();
    engine.insert_program(automate, 0, processing((ORE, 1), (INGOT, 1))).unwrap();
    let chance_ppm = u32::try_from(chance * 10_000).unwrap();
    engine.insert_program(automate, 1, processing((SEED, 1), (SAPLING, 1)).with_chance(chance_ppm)).unwrap();
    engine.insert_program(fabricator, 0, craft(&[(INGOT, 3)], (BUCKET, 1))).unwrap();
    engine.set_automate_targets(automate, Some(PUSH), Some(PULL));
    let machine = Machine {
        recipes: vec![(ORE, INGOT, 100), (SEED, SAPLING, chance)],
        seed: 0x1234_5678,
        ..Machine::default()
    };
    let mut world = World { chests: Chests::default(), machine };
    engine.tick(&mut world);
    Base { engine, world, automate, pc }
}

fn tick(base: &mut Base, ticks: u32) -> Vec<OrderId> {
    let mut done = Vec::new();
    for _ in 0..ticks {
        done.extend(base.engine.tick(&mut base.world).orders_done);
        base.world.machine.step();
    }
    done
}

fn run_until_done(base: &mut Base, id: OrderId, max: u32) -> u32 {
    for tick_count in 1..=max {
        if tick(base, 1).contains(&id) {
            return tick_count;
        }
    }
    panic!("commande pas finie : {:?}", base.engine.order(id));
}

fn amount(base: &mut Base, key: ResourceKey) -> u128 {
    base.engine.network_stock(base.pc).get(&key).copied().unwrap_or(0)
}

fn order(base: &mut Base, key: ResourceKey, count: u128) -> Result<OrderId, LaunchError> {
    let plan = base.engine.request_plan(base.pc, key, count).unwrap();
    base.engine.launch(plan)
}

/// Supports + commandes = départ + produits − consommés, quoi qu'il arrive : ce qui est dans la
/// machine n'est pas dans le moteur.
fn check_ledger(base: &Base, start: &[(ResourceKey, u128)]) {
    let mut engine_items = base.engine.order_items();
    for (_, device) in base.engine.devices() {
        for medium in device.slots().iter().flatten() {
            for (key, amount) in medium.contents() {
                *engine_items.entry(key).or_insert(0) += amount;
            }
        }
    }
    engine_items.retain(|_, amount| *amount > 0);
    let mut expected: BTreeMap<ResourceKey, i128> = start.iter().map(|&(key, amount)| (key, amount as i128)).collect();
    for (&key, crafted) in base.engine.crafted() {
        *expected.entry(key).or_insert(0) += crafted.produced as i128 - crafted.consumed as i128;
    }
    let expected: BTreeMap<ResourceKey, u128> =
        expected.into_iter().filter(|(_, amount)| *amount != 0).map(|(key, amount)| (key, amount as u128)).collect();
    assert_eq!(engine_items, expected);
}

#[test]
fn an_automate_feeds_its_machine_and_takes_back_the_results() {
    let start = [(ORE, 10)];
    let mut base = base(&start, 100);
    let id = order(&mut base, INGOT, 10).unwrap();
    let ticks = run_until_done(&mut base, id, 200);
    assert!(ticks < 40, "un lot de 10 d'un coup, 10 ticks de machine : {ticks}");
    assert_eq!(amount(&mut base, INGOT), 10);
    assert_eq!(amount(&mut base, ORE), 0);
    assert!(base.world.machine.total().is_empty());
    check_ledger(&base, &start);
}

#[test]
fn machines_and_fabricators_work_on_the_same_order() {
    let start = [(ORE, 7)];
    let mut base = base(&start, 100);
    // 2 seaux : 6 lingots, de 6 minerais.
    let id = order(&mut base, BUCKET, 2).unwrap();
    run_until_done(&mut base, id, 400);
    assert_eq!(amount(&mut base, BUCKET), 2);
    assert_eq!(amount(&mut base, ORE), 1);
    check_ledger(&base, &start);
}

#[test]
fn an_uncertain_craft_plans_n_over_p_tries_and_returns_what_is_left() {
    let start = [(SEED, 40)];
    let mut base = base(&start, 50);
    let plan = base.engine.request_plan(base.pc, SAPLING, 8).unwrap();
    let Some(nexus_engine::PlanStatus::Done(nexus_engine::PlanOutcome::Ready(ready))) = base.engine.plan_status(plan) else { panic!() };
    // 8 ÷ 0,5 = 16 essais, 16 graines réservées.
    assert_eq!(ready.steps[0].executions, 16);
    assert_eq!(ready.from_stock, [(SEED, 16)]);
    let id = base.engine.launch(plan).unwrap();
    run_until_done(&mut base, id, 2_000);
    let saplings = amount(&mut base, SAPLING);
    assert!(saplings >= 8, "au moins ce qui était demandé : {saplings}");
    // Tout ce qui n'a pas servi revient ; la machine est vide.
    assert!(base.world.machine.total().is_empty());
    check_ledger(&base, &start);
}

#[test]
fn bad_luck_retries_from_the_stock_then_stalls() {
    // Une machine qui ne réussit jamais : 4 essais prévus pour 2 pousses à 50 %, puis jusqu'à 12.
    let start = [(SEED, 20)];
    let mut base = base(&start, 50);
    base.world.machine.recipes = vec![(SEED, SAPLING, 0)];
    let id = order(&mut base, SAPLING, 2).unwrap();
    tick(&mut base, 25 * 20);
    let order = base.engine.order(id).expect("pas finie");
    assert_eq!(order.stall(), Some(Stall::Unlucky), "tout de suite, sans attendre 30 s");
    assert_eq!(order.steps()[0].tries, 12, "3 × N ÷ p essais");
    // 12 graines brûlées, 8 restent au stock.
    assert_eq!(amount(&mut base, SEED), 8);
    // « Continuer » : encore 4 essais, toujours sans succès.
    assert!(base.engine.continue_order(id));
    tick(&mut base, 12 * 20);
    assert_eq!(base.engine.order(id).unwrap().steps()[0].tries, 16);
    assert_eq!(base.engine.order(id).unwrap().stall(), Some(Stall::Unlucky));
    assert_eq!(amount(&mut base, SEED), 4);
    base.engine.cancel_order(id);
    tick(&mut base, 5);
    assert!(base.engine.order(id).is_none());
    check_ledger(&base, &start);
}

#[test]
fn waiting_for_an_empty_machine_holds_the_lot_back() {
    let start = [(ORE, 4)];
    let mut base = base(&start, 100);
    base.engine.set_automate_wait(base.automate, true);
    base.world.machine.foreign.insert(DIRT_BLOCK, 1);
    let id = order(&mut base, INGOT, 4).unwrap();
    tick(&mut base, 40);
    assert!(base.world.machine.input.is_empty(), "la machine n'est pas vide : rien ne part");
    base.world.machine.foreign.clear();
    run_until_done(&mut base, id, 100);
    assert_eq!(amount(&mut base, INGOT), 4);
}

#[test]
fn a_broken_automate_leaves_its_lot_in_the_machine() {
    let start = [(ORE, 10)];
    let mut base = base(&start, 100);
    let id = order(&mut base, INGOT, 10).unwrap();
    tick(&mut base, 4);
    let removed = base.engine.remove_device(base.automate).unwrap();
    assert_eq!(removed.programs.len(), 2);
    // Les minerais pas encore fondus sont dans la machine ; les lingots déjà repris reviennent.
    let in_machine = base.world.machine.total();
    assert!(!in_machine.is_empty());
    check_ledger(&base, &start);
    base.engine.cancel_order(id);
    tick(&mut base, 5);
    assert!(base.engine.order(id).is_none());
    check_ledger(&base, &start);
}

#[test]
fn a_lot_in_a_machine_survives_a_save_and_reload() {
    let start = [(ORE, 20)];
    let mut base = base(&start, 100);
    let id = order(&mut base, INGOT, 20).unwrap();
    tick(&mut base, 5);
    let state = base.engine.state();
    assert_eq!(state.orders[0].machine_lots.len(), 1, "le lot est dans la machine");
    let mut engine = Engine::from_state(Balance::default(), state.clone()).unwrap();
    assert_eq!(engine.state(), state, "relu à l'identique");
    engine.set_automate_targets(base.automate, Some(PUSH), Some(PULL));
    base.engine = engine;
    run_until_done(&mut base, id, 200);
    assert_eq!(amount(&mut base, INGOT), 20);
    assert!(base.world.machine.total().is_empty());
}

#[test]
fn programs_go_to_the_right_machines() {
    let mut engine = Engine::new(Balance::default());
    let automate = engine.place_device(at(0), DeviceKind::Automate).unwrap();
    let fabricator = engine.place_device(at(1), DeviceKind::Fabricator(Tier::One)).unwrap();
    assert!(engine.insert_program(fabricator, 0, processing((ORE, 1), (INGOT, 1))).is_err());
    assert!(engine.insert_program(automate, 0, craft(&[(INGOT, 3)], (BUCKET, 1))).is_err());
    assert!(engine.insert_program(automate, 0, processing((ORE, 1), (INGOT, 1))).is_ok());
    // La chance ne vaut que pour un traitement.
    assert_eq!(craft(&[(INGOT, 1)], (BUCKET, 1)).with_chance(10).chance(), CERTAIN);
}

#[test]
fn a_program_sets_its_own_max_tries() {
    let start = [(SEED, 40)];
    let mut base = base(&start, 50);
    // La même clé, mais jusqu'à 10 × N ÷ p essais au lieu de 3.
    let program = processing((SEED, 1), (SAPLING, 1)).with_chance(500_000).with_max_tries(10);
    base.engine.take_program(base.automate, 1);
    base.engine.insert_program(base.automate, 1, program).unwrap();
    base.world.machine.recipes = vec![(SEED, SAPLING, 0)];
    let id = order(&mut base, SAPLING, 2).unwrap();
    for _ in 0..200 {
        tick(&mut base, 20);
        if base.engine.order(id).unwrap().stall() == Some(Stall::Unlucky) {
            break;
        }
    }
    let order = base.engine.order(id).expect("pas finie");
    assert_eq!(order.stall(), Some(Stall::Unlucky), "essais : {}", order.steps()[0].tries);
    assert_eq!(order.steps()[0].tries, 40, "10 × N ÷ p essais");
    assert_eq!(amount(&mut base, SEED), 0);
    // Une recette d'établi n'a pas d'essais max à régler.
    assert_eq!(craft(&[(INGOT, 1)], (BUCKET, 1)).with_max_tries(10).max_tries(), 3);
    base.engine.cancel_order(id);
    tick(&mut base, 5);
    check_ledger(&base, &start);
}
