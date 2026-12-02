//! L'onduleur (spec 2) : en bloc ou en module de baie, il agrandit la réserve du réseau.

mod common;

use common::*;
use nexus_engine::{Balance, DeviceKind, Engine, ServerKind, Tier};

#[test]
fn a_ups_block_holds_a_large_reserve_for_its_network() {
    let mut engine = engine();
    let ups = engine.place_device(at(0), DeviceKind::Ups(Tier::One)).unwrap();
    let pc = engine.place_device(at(1), DeviceKind::Pc).unwrap();
    engine.tick(&mut Chests::default());
    assert_eq!(engine.receive_energy(ups, 250_000), 100_000, "100 000 FE au plus");
    assert_eq!(engine.receive_energy(pc, 5_000), 1_000, "le PC garde son tampon");
    assert_eq!(engine.network_energy(pc), 101_000);
    // Le PC consomme 1 FE par tick : le réseau paie sur la réserve commune.
    run(&mut engine, &mut Chests::default(), 2_000);
    assert_eq!(engine.network_energy(pc), 101_000 - 2_000);
    assert!(engine.device(pc).unwrap().powered());
}

#[test]
fn a_ups_module_grows_its_rack_and_leaves_with_its_energy() {
    let mut engine = engine();
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    engine.insert_server(rack, 0, ServerKind::Ups(Tier::Two), Vec::new()).unwrap();
    engine.tick(&mut Chests::default());
    assert_eq!(engine.device(rack).unwrap().capacity(engine.balance()), 1_000 + 500_000);
    assert_eq!(engine.receive_energy(rack, 600_000), 501_000);
    let module = engine.take_server(rack, 0).unwrap();
    assert_eq!(module.kind, ServerKind::Ups(Tier::Two));
    // Sans le module, la baie garde son tampon ; le reste part avec lui.
    assert_eq!(engine.device(rack).unwrap().energy(), 1_000);
    assert_eq!(engine.network_energy(rack), 1_000);
    // Les vérifications du moteur (réserve = somme des tampons) tournent à chaque tick.
    run(&mut engine, &mut Chests::default(), 10);
}

#[test]
fn reserves_survive_a_save_and_reload() {
    let mut engine = engine();
    let ups = engine.place_device(at(0), DeviceKind::Ups(Tier::Two)).unwrap();
    let rack = engine.place_device(at(1), DeviceKind::Rack).unwrap();
    engine.insert_server(rack, 1, ServerKind::Ups(Tier::One), Vec::new()).unwrap();
    engine.tick(&mut Chests::default());
    engine.receive_energy(ups, 900_000);
    engine.receive_energy(rack, 40_000);
    let state = engine.state();
    let mut reloaded = Engine::from_state(Balance::default(), state.clone()).unwrap();
    assert_eq!(reloaded.state(), state);
    assert_eq!(reloaded.network_energy(ups), 940_000);
    // Une config qui baisse les modules ramène la baie à sa nouvelle capacité.
    let mut smaller = Balance::default();
    smaller.ups_module_capacity[0] = 10_000;
    reloaded.set_balance(smaller);
    assert_eq!(reloaded.device(rack).unwrap().energy(), 11_000);
    run(&mut reloaded, &mut Chests::default(), 5);
}

#[test]
fn a_charger_draws_on_the_network_reserve() {
    let mut engine = engine();
    let ups = engine.place_device(at(0), DeviceKind::Ups(Tier::One)).unwrap();
    let charger = engine.place_device(at(1), DeviceKind::Charger).unwrap();
    engine.tick(&mut Chests::default());
    engine.receive_energy(ups, 10_000);
    engine.tick(&mut Chests::default());
    assert_eq!(engine.draw_energy(charger, 3_000), 3_000);
    assert_eq!(engine.network_energy(charger), 7_000);
    assert_eq!(engine.device(ups).unwrap().energy(), 7_000, "la réserve suit la somme des tampons");
    assert_eq!(engine.draw_energy(charger, 50_000), 7_000, "pas plus que la réserve");
    run(&mut engine, &mut Chests::default(), 5);
    assert_eq!(engine.draw_energy(charger, 10), 0, "réseau sans énergie : le chargeur est en pause");
}
