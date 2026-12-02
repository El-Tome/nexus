//! L'antenne satellite (spec 11.1) : un réseau voit celui d'une autre dimension. Chaque
//! dimension a son moteur ; la couche de jeu tient la vue à jour et fait les prises sur les
//! deux moteurs à la fois. Ici, deux moteurs jouent les deux dimensions.

mod common;

use std::collections::BTreeMap;

use common::*;
use nexus_engine::{DeviceKind, Engine, Medium, MediumFamily, Pos, ServerKind, Tier};

fn side(stone: u128) -> (Engine, nexus_engine::DeviceId) {
    let mut engine = engine();
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    engine.insert_server(rack, 0, ServerKind::Network, Vec::new()).unwrap();
    let disk = Medium::with_contents(MediumFamily::HardDrive, Tier::One, [(STONE, stone)].into_iter().filter(|(_, n)| *n > 0));
    engine.insert_server(rack, 1, ServerKind::Storage, vec![Some(disk)]).unwrap();
    let ups = engine.place_device(at(1), DeviceKind::Ups(Tier::One)).unwrap();
    let pc = engine.place_device(at(2), DeviceKind::Pc).unwrap();
    engine.place_device(Pos::new(0, 1, 0), DeviceKind::Satellite).unwrap();
    engine.tick(&mut Chests::default());
    engine.receive_energy(ups, 100_000);
    engine.tick(&mut Chests::default());
    (engine, pc)
}

#[test]
fn a_network_sees_the_other_dimension_through_its_antenna() {
    let (mut overworld, pc_a) = side(100);
    let (mut nether, pc_b) = side(0);
    assert!(overworld.has_satellite(pc_a) && nether.has_satellite(pc_b));
    // La couche de jeu recopie le stock propre de l'autre côté (ses clés à elle).
    let view: BTreeMap<_, _> = overworld.own_stock(pc_a);
    let network_b = nether.network_id_of(pc_b).unwrap();
    nether.set_remote_view(network_b, view);
    assert_eq!(nether.network_amount(pc_b, STONE), 100);
    assert_eq!(nether.network_stock(pc_b).get(&STONE), Some(&100));
    assert_eq!(nether.own_amount(pc_b, STONE), 0, "la vue ne compte pas comme du stock propre");
    // Le terminal de B ne prend rien lui-même dans la vue : c'est la couche de jeu qui sort
    // les objets de A, puis met la vue à jour.
    assert_eq!(nether.take_now(pc_b, STONE, 10), 0);
    assert_eq!(overworld.withdraw(pc_a, STONE, 10), 10);
    nether.update_remote_view(network_b, &[(STONE, overworld.own_amount(pc_a, STONE))]);
    assert_eq!(nether.network_amount(pc_b, STONE), 90);
    nether.update_remote_view(network_b, &[(STONE, 0)]);
    assert!(nether.network_stock(pc_b).is_empty());
}

#[test]
fn a_linked_antenna_draws_128_fe_per_tick() {
    let (mut engine, pc) = side(0);
    let start = engine.network_energy(pc);
    // PC 1, baie 2 au repos ; l'antenne sans liaison ne consomme rien.
    run(&mut engine, &mut Chests::default(), 10);
    let idle = start - engine.network_energy(pc);
    engine.set_satellites_linked(pc, true);
    let before = engine.network_energy(pc);
    run(&mut engine, &mut Chests::default(), 10);
    assert_eq!(before - engine.network_energy(pc), idle + 10 * 128);
    engine.set_satellites_linked(pc, false);
    let before = engine.network_energy(pc);
    run(&mut engine, &mut Chests::default(), 10);
    assert_eq!(before - engine.network_energy(pc), idle);
}

#[test]
fn without_a_network_server_there_is_no_satellite_link() {
    let (mut engine, pc) = side(0);
    let rack = engine.device_at(at(0)).unwrap();
    engine.take_server(rack, 0).unwrap();
    engine.tick(&mut Chests::default());
    assert!(!engine.has_satellite(pc));
}

#[test]
fn an_antenna_takes_a_fiber() {
    use nexus_engine::CableKind;
    let mut engine = engine();
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    for x in 1..40 {
        engine.place_cable(at(x), CableKind::Fiber(Tier::One)).unwrap();
    }
    let antenna = engine.place_device(at(40), DeviceKind::Satellite).unwrap();
    engine.tick(&mut Chests::default());
    assert_eq!(engine.topology().network_index(antenna), engine.topology().network_index(rack));
}
