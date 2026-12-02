//! Formation du réseau, longueur de cuivre et identifiants (spec 1.1, 1.2).

mod common;

use common::*;
use nexus_engine::{DeviceKind, Pos, Tier};

#[test]
fn adjacent_blocks_form_one_network_and_a_cut_splits_it() {
    let mut engine = engine();
    let left = drive(&mut engine, at(0), 0);
    copper(&mut engine, 1, 5, Tier::One);
    let right = drive(&mut engine, at(6), 0);
    assert_eq!(engine.topology().networks().len(), 1);

    engine.remove_cable(at(3));
    let topology = engine.topology();
    assert_eq!(topology.networks().len(), 2);
    assert_ne!(topology.network_index(left), topology.network_index(right));
}

#[test]
fn copper_stops_transmitting_past_its_max_length() {
    let mut engine = engine();
    drive(&mut engine, at(0), 0);
    copper(&mut engine, 1, 20, Tier::One);
    let topology = engine.topology();
    assert_eq!(topology.copper_distance(at(1)), Some(1));
    assert_eq!(topology.copper_distance(at(16)), Some(16));
    assert_eq!(topology.copper_distance(at(17)), None, "le niveau 1 s'arrête à 16 blocs");
    assert_eq!(topology.networks()[0].cables.len(), 16);
}

#[test]
fn length_counts_from_the_nearest_origin() {
    let mut engine = engine();
    drive(&mut engine, at(0), 0);
    copper(&mut engine, 1, 30, Tier::One);
    drive(&mut engine, at(31), 0);
    let topology = engine.topology();
    assert_eq!(topology.networks().len(), 1, "30 blocs entre deux lecteurs : 15 de chaque côté");
    assert_eq!(topology.copper_distance(at(15)), Some(15));
    assert_eq!(topology.copper_distance(at(16)), Some(15));
}

#[test]
fn a_higher_tier_reaches_further() {
    let mut engine = engine();
    drive(&mut engine, at(0), 0);
    copper(&mut engine, 1, 40, Tier::Two);
    assert_eq!(engine.topology().copper_distance(at(32)), Some(32));
    assert_eq!(engine.topology().copper_distance(at(33)), None);
}

#[test]
fn cables_past_their_length_show_red_but_lone_cables_do_not() {
    let mut engine = engine();
    drive(&mut engine, at(0), 0);
    copper(&mut engine, 1, 20, Tier::One);
    // Une ligne de câble qui ne touche aucune origine : elle n'est reliée à rien.
    for z in 5..8 {
        engine.place_cable(nexus_engine::Pos::new(0, 0, z), nexus_engine::CableKind::Copper(Tier::One)).unwrap();
    }
    let red: Vec<i32> = engine.topology().out_of_range().iter().map(|pos| pos.x).collect();
    assert_eq!(red, [17, 18, 19, 20], "au-delà des 16 blocs du cuivre 1");

    let version = engine.topology_version();
    engine.place_device(at(21), nexus_engine::DeviceKind::DesktopDrive).unwrap();
    assert!(engine.topology().out_of_range().is_empty(), "un lecteur au bout : tout est à portée");
    assert!(engine.topology_version() > version);
}

#[test]
fn a_network_without_rack_or_pc_has_no_id() {
    let mut engine = engine();
    drive(&mut engine, at(0), 0);
    assert_eq!(engine.topology().networks()[0].id, None);
}

#[test]
fn the_older_pc_keeps_the_id_when_the_network_splits() {
    let mut engine = engine();
    let first = engine.place_device(at(0), DeviceKind::Pc).unwrap();
    copper(&mut engine, 1, 3, Tier::One);
    let second = engine.place_device(at(4), DeviceKind::Pc).unwrap();
    let id = engine.topology().networks()[0].id.expect("un PC ancre le réseau");
    assert_eq!(engine.device(second).unwrap().network_id(), Some(id), "tous les ancrages l'adoptent");

    engine.remove_cable(at(2));
    let topology = engine.topology();
    assert_eq!(topology.network_of(first).unwrap().id, Some(id));
    let other = topology.network_of(second).unwrap().id.expect("toujours ancré");
    assert_ne!(other, id);
}

#[test]
fn reconnecting_restores_a_single_id_and_a_rack_wins_over_a_pc() {
    let mut engine = engine();
    let pc = engine.place_device(at(0), DeviceKind::Pc).unwrap();
    let pc_id = engine.topology().network_of(pc).unwrap().id.unwrap();
    let rack = engine.place_device(at(10), DeviceKind::Rack).unwrap();
    let rack_id = engine.topology().network_of(rack).unwrap().id.unwrap();
    assert_ne!(pc_id, rack_id);

    copper(&mut engine, 1, 9, Tier::One);
    let topology = engine.topology();
    assert_eq!(topology.networks().len(), 1);
    assert_eq!(topology.networks()[0].id, Some(rack_id), "la baie passe avant le PC");
    assert_eq!(engine.device(pc).unwrap().network_id(), Some(rack_id));
}

#[test]
fn a_network_without_anchor_takes_the_id_back_when_reconnected() {
    let mut engine = engine();
    let pc = engine.place_device(at(0), DeviceKind::Pc).unwrap();
    copper(&mut engine, 1, 3, Tier::One);
    let drive = drive(&mut engine, at(4), 0);
    let id = engine.topology().networks()[0].id.unwrap();

    engine.remove_cable(at(2));
    assert_eq!(engine.topology().network_of(drive).unwrap().id, None);
    engine.place_cable(at(2), nexus_engine::CableKind::Copper(Tier::One)).unwrap();
    assert_eq!(engine.topology().network_of(drive).unwrap().id, Some(id));
    assert_eq!(engine.topology().network_of(pc).unwrap().id, Some(id));
}

#[test]
fn a_block_cannot_hold_two_things() {
    let mut engine = engine();
    drive(&mut engine, Pos::new(0, 0, 0), 0);
    assert!(engine.place_cable(Pos::new(0, 0, 0), nexus_engine::CableKind::Copper(Tier::One)).is_err());
    assert!(engine.place_device(Pos::new(0, 0, 0), DeviceKind::Pc).is_err());
}
