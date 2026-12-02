//! Fibre, switchs et faisceaux (spec 1.2 et 1.3).

mod common;

use common::*;
use nexus_engine::{
    Balance, CableKind, DeviceId, DeviceKind, Engine, Medium, MediumFamily, Pos, ServerKind, Side, Tier,
};

fn fiber(engine: &mut Engine, from: i32, to: i32) {
    for x in from..=to {
        engine.place_cable(at(x), CableKind::Fiber(Tier::One)).unwrap();
    }
}

/// Un faisceau qui part du switch en `at(0)` vers l'est, de `at(1)` à `at(length)`.
fn bundle(engine: &mut Engine, length: i32) {
    for x in 1..=length {
        engine.place_cable(at(x), CableKind::Bundle(Side::West)).unwrap();
    }
}

fn joined(engine: &mut Engine, a: DeviceId, b: DeviceId) -> bool {
    let topology = engine.topology();
    topology.network_index(a).is_some() && topology.network_index(a) == topology.network_index(b)
}

/// Un lecteur posé au-dessus du bloc `x`.
fn drive_above(engine: &mut Engine, x: i32) -> DeviceId {
    engine.place_device(Pos::new(x, 1, 0), DeviceKind::DesktopDrive).unwrap()
}

#[test]
fn fiber_has_no_length_limit() {
    let mut engine = engine();
    let first = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    fiber(&mut engine, 1, 300);
    let second = engine.place_device(at(301), DeviceKind::LargeRack).unwrap();
    assert!(joined(&mut engine, first, second));
    assert!(engine.topology().out_of_range().is_empty());
}

#[test]
fn only_switches_and_racks_plug_into_fiber() {
    let mut engine = engine();
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    fiber(&mut engine, 1, 3);
    let drive = engine.place_device(at(4), DeviceKind::DesktopDrive).unwrap();
    let pc = engine.place_device(Pos::new(2, 1, 0), DeviceKind::Pc).unwrap();
    assert!(!joined(&mut engine, rack, drive), "un lecteur ne se branche pas sur la fibre");
    assert!(!joined(&mut engine, rack, pc), "un PC non plus");

    engine.remove_device(drive);
    let switch = engine.place_device(at(4), DeviceKind::Switch(Tier::One)).unwrap();
    assert!(joined(&mut engine, rack, switch));
}

#[test]
fn copper_and_fiber_do_not_plug_into_each_other() {
    let mut engine = engine();
    let first = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    copper(&mut engine, 1, 2, Tier::One);
    fiber(&mut engine, 3, 5);
    let second = engine.place_device(at(6), DeviceKind::Rack).unwrap();
    assert!(!joined(&mut engine, first, second), "il faut un switch entre le cuivre et la fibre");

    // Le switch fait le lien : du cuivre d'un côté, de la fibre de l'autre.
    engine.remove_cable(at(3));
    engine.place_device(at(3), DeviceKind::Switch(Tier::One)).unwrap();
    assert!(joined(&mut engine, first, second));
}

#[test]
fn each_device_on_a_bundle_takes_a_strand_until_none_is_left() {
    let mut engine = engine();
    let switch = engine.place_device(at(0), DeviceKind::Switch(Tier::One)).unwrap();
    bundle(&mut engine, 20);
    // Un lecteur tous les deux blocs, pour qu'ils ne se touchent pas entre eux.
    let drives: Vec<DeviceId> = (0..10).map(|i| drive_above(&mut engine, 1 + 2 * i)).collect();
    let connected: Vec<bool> = drives.iter().map(|&drive| joined(&mut engine, switch, drive)).collect();
    assert_eq!(connected, [true, true, true, true, true, true, true, true, false, false], "8 brins");

    // Le faisceau s'amincit après chaque appareil.
    let topology = engine.topology();
    let free = |x| topology.bundle(at(x)).unwrap().free;
    assert_eq!((free(1), free(2), free(3), free(16), free(17)), (8, 7, 7, 0, 0));
    assert_eq!(topology.bundle(at(1)).unwrap().next, Some(Side::East));
    assert_eq!(topology.bundle(at(20)).unwrap().next, None);

    // Un appareil part : le suivant prend le brin libéré.
    engine.remove_device(drives[0]);
    assert!(joined(&mut engine, switch, drives[8]));
}

#[test]
fn a_bundle_reaches_64_blocks_and_no_further() {
    let mut engine = engine();
    let switch = engine.place_device(at(0), DeviceKind::Switch(Tier::Three)).unwrap();
    bundle(&mut engine, 70);
    let near = drive_above(&mut engine, 64);
    let far = drive_above(&mut engine, 66);
    assert!(joined(&mut engine, switch, near));
    assert!(!joined(&mut engine, switch, far));
    let red: Vec<Pos> = (65..=70).map(at).collect();
    assert_eq!(engine.topology().out_of_range(), red.as_slice());
}

#[test]
fn a_bundle_does_not_branch() {
    let mut engine = engine();
    let switch = engine.place_device(at(0), DeviceKind::Switch(Tier::One)).unwrap();
    bundle(&mut engine, 3);
    // Un second bloc qui part du premier, vers le sud : une ramification. Dans l'ordre des côtés,
    // le sud passe avant l'est : c'est lui qui continue, et la suite à l'est reste en rouge.
    let branch = Pos::new(1, 0, 1);
    engine.place_cable(branch, CableKind::Bundle(Side::North)).unwrap();
    let on_branch = engine.place_device(Pos::new(1, 0, 2), DeviceKind::DesktopDrive).unwrap();
    let on_east = drive_above(&mut engine, 3);
    assert!(joined(&mut engine, switch, on_branch));
    assert!(!joined(&mut engine, switch, on_east));
    assert_eq!(engine.topology().out_of_range(), [at(2), at(3)].as_slice());
}

#[test]
fn copper_fiber_and_other_switches_do_not_plug_into_a_bundle() {
    let mut engine = engine();
    let switch = engine.place_device(at(0), DeviceKind::Switch(Tier::One)).unwrap();
    bundle(&mut engine, 4);
    // Un lecteur relié au faisceau par du cuivre, un autre switch collé au milieu de la ligne.
    engine.place_cable(Pos::new(2, 1, 0), CableKind::Copper(Tier::One)).unwrap();
    let drive = engine.place_device(Pos::new(2, 2, 0), DeviceKind::DesktopDrive).unwrap();
    let other = engine.place_device(Pos::new(4, 1, 0), DeviceKind::Switch(Tier::One)).unwrap();
    assert!(!joined(&mut engine, switch, drive));
    assert!(!joined(&mut engine, switch, other));
}

/// Une baie pleine de disques durs en `at(-2)`, du cuivre 3 jusqu'au switch en `at(0)`, un
/// faisceau vers l'est et un lecteur au-dessus des blocs 1, 3, 5 et 7, chacun avec un transfert
/// vers la baie. Un onduleur créatif tient l'énergie.
fn four_drives_through_a_switch(balance: Balance) -> (Engine, Vec<nexus_engine::TransferId>) {
    let mut engine = Engine::new(balance);
    let rack = engine.place_device(at(-2), DeviceKind::Rack).unwrap();
    engine.place_device(at(-3), DeviceKind::CreativeUps).unwrap();
    let media = (0..4).map(|_| Some(Medium::new(MediumFamily::HardDrive, Tier::One))).collect();
    engine.insert_server(rack, 0, ServerKind::Storage, media).unwrap();
    engine.place_cable(at(-1), CableKind::Copper(Tier::Three)).unwrap();
    engine.place_device(at(0), DeviceKind::Switch(Tier::One)).unwrap();
    bundle(&mut engine, 8);
    let drives: Vec<DeviceId> = [1, 3, 5, 7].into_iter().map(|x| drive_above(&mut engine, x)).collect();
    engine.tick(&mut Chests::default());
    let transfers = drives.iter().map(|&drive| engine.import(drive, CHEST, STONE, 10_000).unwrap()).collect();
    (engine, transfers)
}

#[test]
fn bundle_strands_are_dedicated_but_the_switch_has_a_limit() {
    // Assez de bande passante dans le switch : chaque lecteur a ses 2 Mo/s, sans partager le
    // faisceau.
    let (mut engine, transfers) = four_drives_through_a_switch(Balance::default());
    run(&mut engine, &mut Chests::with(CHEST, STONE, 100_000), 10);
    for transfer in &transfers {
        let bandwidth = engine.transfer(*transfer).unwrap().bandwidth.expect("au travail");
        assert_eq!(bandwidth.granted, bandwidth.demand);
    }

    // Un switch de 4 Mo/s pour 8 Mo/s demandés : chacun reçoit la moitié.
    let mut balance = Balance::default();
    balance.switches[0].bandwidth = 4;
    let (mut engine, transfers) = four_drives_through_a_switch(balance);
    run(&mut engine, &mut Chests::with(CHEST, STONE, 100_000), 10);
    for transfer in &transfers {
        let bandwidth = engine.transfer(*transfer).unwrap().bandwidth.expect("au travail");
        assert_eq!(bandwidth.granted * 2, bandwidth.demand);
    }
}

#[test]
fn fiber_bundles_and_switches_survive_a_reload() {
    let mut engine = engine();
    engine.place_device(at(-1), DeviceKind::Rack).unwrap();
    engine.place_cable(at(-2), CableKind::Fiber(Tier::Two)).unwrap();
    let switch = engine.place_device(at(0), DeviceKind::Switch(Tier::Two)).unwrap();
    bundle(&mut engine, 3);
    let drive = drive_above(&mut engine, 2);
    let saved = engine.state();
    let mut reloaded = Engine::from_state(Balance::default(), saved.clone()).unwrap();
    assert_eq!(reloaded.state(), saved);
    assert!(joined(&mut reloaded, switch, drive));
}
