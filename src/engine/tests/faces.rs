//! Une face par ingrédient (spec 7.5) : un four prend son minerai par le dessus et son
//! combustible par le côté ; un programme dit par où entre chaque ingrédient.

mod common;

use std::collections::BTreeMap;

use common::*;
use nexus_engine::{
    Balance, DeviceKind, Engine, ExternalId, Externals, Medium, MediumFamily, Part, PortFilter, Processor, Program,
    ProgramKind, RamStick, ResourceKey, ServerKind, Side, Tier,
};

const ORE: ResourceKey = ResourceKey(20);
const COAL: ResourceKey = ResourceKey(21);
const INGOT: ResourceKey = ResourceKey(22);
/// Le dessus du four (la face qui touche l'automate), son côté ouest, et toutes ses cases.
const TOP: ExternalId = ExternalId(100);
const WEST: ExternalId = ExternalId(101);
const ALL: ExternalId = ExternalId(102);

/// Un four : le dessus remplit l'entrée (n'importe quel objet, un type à la fois), le côté
/// remplit le combustible (du charbon seulement). Il fond un minerai par tick, avec un charbon.
#[derive(Default)]
struct Furnace {
    input: Option<(ResourceKey, u128)>,
    fuel: u128,
    output: u128,
}

impl Furnace {
    fn step(&mut self) {
        if let Some((ORE, count)) = self.input
            && self.fuel > 0
        {
            self.fuel -= 1;
            self.output += 1;
            self.input = (count > 1).then_some((ORE, count - 1));
        }
    }
}

impl Externals for Furnace {
    fn available(&mut self, inventory: ExternalId, key: ResourceKey, max: u128) -> u128 {
        if inventory == ALL && key == INGOT { self.output.min(max) } else { 0 }
    }

    fn space(&mut self, inventory: ExternalId, key: ResourceKey, max: u128) -> u128 {
        match inventory {
            TOP => match self.input {
                None => max.min(64),
                Some((held, count)) if held == key => max.min(64 - count),
                Some(_) => 0,
            },
            WEST if key == COAL => max.min(64 - self.fuel),
            _ => 0,
        }
    }

    fn take(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128 {
        if inventory != ALL || key != INGOT {
            return 0;
        }
        let taken = self.output.min(amount);
        self.output -= taken;
        taken
    }

    fn put(&mut self, inventory: ExternalId, key: ResourceKey, amount: u128) -> u128 {
        let accepted = self.space(inventory, key, amount);
        match inventory {
            TOP => self.input = Some((key, self.input.map_or(0, |(_, count)| count) + accepted)),
            WEST => self.fuel += accepted,
            _ => {}
        }
        accepted
    }

    fn offered(&mut self, inventory: ExternalId, _: &PortFilter) -> Vec<(ResourceKey, u128)> {
        let mut all = BTreeMap::new();
        if inventory == ALL {
            if let Some((key, count)) = self.input {
                all.insert(key, count);
            }
            if self.output > 0 {
                all.insert(INGOT, self.output);
            }
        }
        all.into_iter().collect()
    }
}

fn smelt(faces: bool) -> (Engine, Furnace, nexus_engine::DeviceId) {
    let mut engine = Engine::new(Balance::default());
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    engine.place_device(at(1), DeviceKind::CreativeUps).unwrap();
    let automate = engine.place_device(at(2), DeviceKind::Automate).unwrap();
    let pc = engine.place_device(at(3), DeviceKind::Pc).unwrap();
    let parts = vec![Some(Part::Processor(Processor::Standard)), None, Some(Part::Ram(RamStick::Gb2)), None, None, None];
    engine.insert_compute_server(rack, 0, parts).unwrap();
    let disk = Medium::with_contents(MediumFamily::HardDrive, Tier::One, [(ORE, 8), (COAL, 8)]);
    engine.insert_server(rack, 1, ServerKind::Storage, vec![Some(disk)]).unwrap();
    let mut program = Program::new(ProgramKind::Processing, [(ORE, 1), (COAL, 1)], [(INGOT, 1)]).unwrap();
    if faces {
        program = program.with_faces([(COAL, Side::West)]);
    }
    engine.insert_program(automate, 0, program).unwrap();
    engine.set_automate_targets(automate, Some(TOP), Some(ALL));
    let mut targets = [None; 6];
    targets[Side::West.index()] = Some(WEST);
    engine.set_automate_faces(automate, targets);
    let mut furnace = Furnace::default();
    engine.tick(&mut furnace);
    let plan = engine.request_plan(pc, INGOT, 8).unwrap();
    engine.launch(plan).unwrap();
    for _ in 0..400 {
        engine.tick(&mut furnace);
        furnace.step();
    }
    (engine, furnace, pc)
}

#[test]
fn each_ingredient_goes_through_its_own_face() {
    let (mut engine, furnace, pc) = smelt(true);
    assert_eq!(engine.orders().count(), 0, "la commande a fini");
    assert_eq!(engine.network_amount(pc, INGOT), 8);
    assert_eq!((furnace.fuel, furnace.output), (0, 0));
}

#[test]
fn without_faces_the_fuel_lands_in_the_input() {
    let (engine, furnace, _) = smelt(false);
    // Le charbon n'a pas sa face : il ne trouve pas de place par le dessus déjà pris par le
    // minerai, et le lot n'entre pas en entier (tout ou rien).
    assert_eq!(engine.orders().count(), 1, "la commande attend");
    assert_eq!(furnace.output, 0);
    assert!(furnace.fuel == 0);
}

#[test]
fn faces_survive_a_save_and_reload_and_only_count_for_inputs() {
    let program = Program::new(ProgramKind::Processing, [(ORE, 1), (COAL, 1)], [(INGOT, 1)])
        .unwrap()
        .with_faces([(COAL, Side::West), (INGOT, Side::Up), (COAL, Side::East)]);
    assert_eq!(program.faces(), &[(COAL, Side::West)]);
    let craft = Program::new(ProgramKind::Craft, [(ORE, 1)], [(INGOT, 1)]).unwrap().with_faces([(ORE, Side::Up)]);
    assert!(craft.faces().is_empty(), "une recette d'établi n'a pas de face");
    let mut engine = engine();
    let automate = engine.place_device(at(0), DeviceKind::Automate).unwrap();
    engine.insert_program(automate, 0, program.clone()).unwrap();
    let reloaded = Engine::from_state(Balance::default(), engine.state()).unwrap();
    assert_eq!(reloaded.device(automate).unwrap().programs()[0].as_ref(), Some(&program));
}
