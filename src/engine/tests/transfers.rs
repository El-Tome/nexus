//! Bande passante, placement des objets et énergie (spec 1.4, 2, 5.2).

mod common;

use common::*;
use nexus_engine::{Blocked, DeviceKind, ExternalId, Medium, MediumFamily, Pos, Tier};

/// Lecteur d'entrée vide en 0, câble cuivre 1 de 1 à 3, lecteur avec une disquette en 4.
fn two_drives() -> (nexus_engine::Engine, nexus_engine::DeviceId, nexus_engine::DeviceId) {
    let mut engine = engine();
    let entry = drive(&mut engine, at(0), 0);
    copper(&mut engine, 1, 3, Tier::One);
    let storage = drive(&mut engine, at(4), 1);
    (engine, entry, storage)
}

#[test]
fn a_drive_moves_ten_items_per_second() {
    let (mut engine, entry, _) = two_drives();
    let mut chests = Chests::with(CHEST, STONE, 100);
    engine.import(entry, CHEST, STONE, 100).unwrap();

    run(&mut engine, &mut chests, 2);
    assert_eq!(engine.network_stock(entry).get(&STONE), Some(&1), "un objet tous les 2 ticks");
    run(&mut engine, &mut chests, 18);
    assert_eq!(engine.network_stock(entry)[&STONE], 10);
    assert_eq!(chests.amount(CHEST, STONE), 90);
}

#[test]
fn two_machines_that_fit_in_the_cable_both_run_at_full_speed() {
    let (mut engine, entry, _) = two_drives();
    // Un second lecteur d'entrée branché sur le même câble, au-dessus du premier bloc :
    // 2 + 2 Mo/s tiennent dans les 10 Mo/s du cuivre 1.
    let other = drive(&mut engine, Pos::new(1, 1, 0), 0);
    let other_chest = ExternalId(2);
    let mut chests = Chests::with(CHEST, STONE, 100);
    chests.items.insert((other_chest, DIRT), 100);
    engine.import(entry, CHEST, STONE, 100).unwrap();
    engine.import(other, other_chest, DIRT, 100).unwrap();

    run(&mut engine, &mut chests, 40);
    let stock = engine.network_stock(entry);
    assert_eq!(stock[&STONE], 20, "10 objets/s chacun pendant 2 secondes");
    assert_eq!(stock[&DIRT], 20);
}

#[test]
fn an_overloaded_cable_slows_every_machine_in_proportion() {
    // Un PC (8 Mo/s, 64 objets/s) en 0, cuivre 1 (10 Mo/s) de 1 à 3, le stockage en 4.
    let mut engine = engine();
    let pc = engine.place_device(at(0), DeviceKind::Pc).unwrap();
    engine.receive_energy(pc, 1_000);
    copper(&mut engine, 1, 3, Tier::One);
    let storage = drive(&mut engine, at(4), 2);
    let other_chest = ExternalId(2);
    let mut chests = Chests::with(CHEST, STONE, 1_000);
    chests.items.insert((other_chest, DIRT), 1_000);
    let first = engine.import(pc, CHEST, STONE, 1_000).unwrap();
    run(&mut engine, &mut chests, 20);
    assert_eq!(engine.network_stock(storage)[&STONE], 64, "seul, il tient dans le câble");

    // Un second PC sur le même câble : 16 Mo/s demandés pour 10, soit 5 chacun et 40 objets/s.
    let other = engine.place_device(Pos::new(1, 1, 0), DeviceKind::Pc).unwrap();
    engine.import(other, other_chest, DIRT, 1_000).unwrap();
    run(&mut engine, &mut chests, 20);
    let stock = engine.network_stock(storage);
    assert_eq!(stock[&STONE], 64 + 40);
    assert_eq!(stock[&DIRT], 40);
    let bandwidth = engine.transfer(first).unwrap().bandwidth.unwrap();
    assert_eq!((bandwidth.granted, bandwidth.demand), (5 * 1_024, 8 * 1_024));
    assert_eq!(bandwidth.tenths_per_second(), 400);
}

#[test]
fn without_a_cable_only_the_machine_speed_counts() {
    let mut engine = engine();
    let entry = drive(&mut engine, at(0), 1);
    let mut chests = Chests::with(CHEST, STONE, 100);
    let transfer = engine.import(entry, CHEST, STONE, 100).unwrap();
    run(&mut engine, &mut chests, 20);
    assert_eq!(stored(&engine), 10);
    let bandwidth = engine.transfer(transfer).unwrap().bandwidth.unwrap();
    assert_eq!(bandwidth.granted, bandwidth.demand);
    assert_eq!(bandwidth.tenths_per_second(), 100);
}

#[test]
fn a_rack_is_not_a_machine() {
    let mut engine = engine();
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    assert!(engine.import(rack, CHEST, STONE, 1).is_none());
}

#[test]
fn items_join_their_kind_then_the_least_full_medium() {
    let mut engine = engine();
    let entry = drive(&mut engine, at(0), 2);
    let mut chests = Chests::with(CHEST, STONE, 10);
    chests.items.insert((CHEST, DIRT), 10);
    // La disquette 1 contient déjà de la pierre, la 0 est vide.
    let mut holding = engine.take_medium(entry, 1).unwrap();
    holding.insert(engine.balance(), STONE, 100);
    engine.insert_medium(entry, 1, holding).unwrap();

    engine.import(entry, CHEST, STONE, 10).unwrap();
    engine.import(entry, CHEST, DIRT, 10).unwrap();
    run(&mut engine, &mut chests, 20);
    let slots = engine.device(entry).unwrap().slots();
    assert_eq!(slots[1].as_ref().unwrap().amount(STONE), 110, "la pierre rejoint la pierre");
    assert_eq!(slots[0].as_ref().unwrap().amount(DIRT), 10, "la terre va au moins rempli");
}

#[test]
fn the_highest_priority_fills_first_and_empties_last() {
    let mut engine = engine();
    let low = drive(&mut engine, at(0), 1);
    let high = drive(&mut engine, at(1), 1);
    engine.set_priority(high, 5);
    let mut chests = Chests::with(CHEST, STONE, 10);
    engine.import(low, CHEST, STONE, 10).unwrap();
    run(&mut engine, &mut chests, 20);
    assert_eq!(engine.device(high).unwrap().slots()[0].as_ref().unwrap().amount(STONE), 10);

    // Un peu de pierre aussi dans le lecteur bas, puis on en ressort 4 : elles viennent du bas.
    let mut medium = engine.take_medium(low, 0).unwrap();
    medium.insert(engine.balance(), STONE, 4);
    engine.insert_medium(low, 0, medium).unwrap();
    engine.export(high, CHEST, STONE, 4).unwrap();
    run(&mut engine, &mut chests, 20);
    assert_eq!(engine.device(low).unwrap().slots()[0].as_ref().unwrap().amount(STONE), 0);
    assert_eq!(engine.device(high).unwrap().slots()[0].as_ref().unwrap().amount(STONE), 10);
}

#[test]
fn when_storage_is_full_items_stay_in_their_chest() {
    let mut engine = engine();
    let entry = drive(&mut engine, at(0), 1);
    let mut floppy = engine.take_medium(entry, 0).unwrap();
    floppy.insert(engine.balance(), STONE, 505);
    engine.insert_medium(entry, 0, floppy).unwrap();
    let mut chests = Chests::with(CHEST, STONE, 20);
    let transfer = engine.import(entry, CHEST, STONE, 20).unwrap();
    run(&mut engine, &mut chests, 30);
    assert_eq!(chests.amount(CHEST, STONE), 20 - 7, "la disquette de 512 est pleine");
    assert_eq!(engine.transfer(transfer).unwrap().blocked, Some(Blocked::NoRoom));
}

#[test]
fn without_energy_nothing_moves_and_it_resumes_when_power_returns() {
    let mut engine = engine();
    let entry = engine.place_device(at(0), nexus_engine::DeviceKind::DesktopDrive).unwrap();
    engine.insert_medium(entry, 0, Medium::new(MediumFamily::Floppy, Tier::One)).unwrap();
    let mut chests = Chests::with(CHEST, STONE, 10);
    let transfer = engine.import(entry, CHEST, STONE, 10).unwrap();
    run(&mut engine, &mut chests, 5);
    assert_eq!(engine.transfer(transfer).unwrap().blocked, Some(Blocked::Unpowered));
    assert_eq!(chests.amount(CHEST, STONE), 10);

    engine.receive_energy(entry, 100);
    run(&mut engine, &mut chests, 20);
    assert_eq!(chests.amount(CHEST, STONE), 0);
}

#[test]
fn the_reserve_drains_and_the_network_pauses_when_empty() {
    let mut engine = engine();
    let entry = engine.place_device(at(0), nexus_engine::DeviceKind::DesktopDrive).unwrap();
    engine.receive_energy(entry, 5);
    run(&mut engine, &mut Chests::default(), 5);
    assert_eq!(engine.network_energy(entry), 0, "1 FE par tick en veille");
    assert!(engine.device(entry).unwrap().powered());
    engine.tick(&mut Chests::default());
    assert!(!engine.device(entry).unwrap().powered());
}

#[test]
fn a_creative_ups_keeps_the_network_powered_forever() {
    let mut engine = engine();
    let entry = engine.place_device(at(0), DeviceKind::DesktopDrive).unwrap();
    engine.insert_medium(entry, 0, Medium::new(MediumFamily::Floppy, Tier::One)).unwrap();
    copper(&mut engine, 1, 1, Tier::One);
    let ups = engine.place_device(at(2), DeviceKind::CreativeUps).unwrap();
    let mut chests = Chests::with(CHEST, STONE, 50);
    engine.import(entry, CHEST, STONE, 50).unwrap();
    run(&mut engine, &mut chests, 200);
    assert_eq!(chests.amount(CHEST, STONE), 0, "50 objets à 10/s, sans autre source d'énergie");
    assert!(engine.device(entry).unwrap().powered());
    let reserve = engine.network_energy(entry);
    assert!(reserve + 10 >= nexus_engine::CREATIVE_ENERGY, "pleine, à la consommation d'un tick près : {reserve}");

    // Cassé, il emporte sa réserve : le réseau retombe à zéro et s'arrête.
    engine.remove_device(ups);
    run(&mut engine, &mut Chests::default(), 2);
    assert_eq!(engine.network_energy(entry), 0);
    assert!(!engine.device(entry).unwrap().powered());
}

#[test]
fn energy_is_capped_by_the_buffer() {
    let mut engine = engine();
    let entry = engine.place_device(at(0), nexus_engine::DeviceKind::DesktopDrive).unwrap();
    assert_eq!(engine.receive_energy(entry, 5_000), 1_000);
    assert_eq!(engine.receive_energy(entry, 10), 0);
}

#[test]
fn cutting_the_cable_pauses_the_transfer_without_losing_anything() {
    let (mut engine, entry, _) = two_drives();
    let mut chests = Chests::with(CHEST, STONE, 30);
    let transfer = engine.import(entry, CHEST, STONE, 30).unwrap();
    run(&mut engine, &mut chests, 20);
    assert_eq!(stored(&engine), 10);

    engine.remove_cable(at(2));
    run(&mut engine, &mut chests, 20);
    assert_eq!(engine.transfer(transfer).unwrap().blocked, Some(Blocked::NoRoom));
    assert_eq!(stored(&engine) + chests.total(), 30);

    engine.place_cable(at(2), nexus_engine::CableKind::Copper(Tier::One)).unwrap();
    run(&mut engine, &mut chests, 40);
    assert_eq!(stored(&engine), 30);
    assert_eq!(chests.total(), 0);
    assert!(engine.transfer(transfer).is_none(), "terminé");
}

#[test]
fn breaking_a_drive_returns_its_media_with_their_contents() {
    let (mut engine, entry, storage) = two_drives();
    let mut chests = Chests::with(CHEST, STONE, 30);
    engine.import(entry, CHEST, STONE, 30).unwrap();
    run(&mut engine, &mut chests, 20);

    let removed = engine.remove_device(storage).unwrap();
    let kept: u128 = removed.media.iter().map(Medium::used).sum();
    assert_eq!(kept, 10);
    run(&mut engine, &mut chests, 20);
    assert_eq!(kept + stored(&engine) + chests.total(), 30);

    let removed = engine.remove_device(entry).unwrap();
    assert_eq!(removed.cancelled.len(), 1, "le transfert entrait par ce lecteur");
}

#[test]
fn an_export_stops_when_the_chest_is_full() {
    let mut engine = engine();
    let entry = drive(&mut engine, at(0), 1);
    let mut floppy = engine.take_medium(entry, 0).unwrap();
    floppy.insert(engine.balance(), STONE, 50);
    engine.insert_medium(entry, 0, floppy).unwrap();
    let mut chests = Chests::default();

    let target = ExternalId(7);
    chests.limit.insert(target, 20);
    let transfer = engine.export(entry, target, STONE, 50).unwrap();
    run(&mut engine, &mut chests, 60);
    assert_eq!(chests.amount(target, STONE), 20);
    assert_eq!(stored(&engine), 30);
    assert_eq!(engine.transfer(transfer).unwrap().blocked, Some(Blocked::NoRoom));
}

#[test]
fn a_desktop_drive_takes_floppies_and_cds_but_not_hard_drives() {
    let mut engine = engine();
    let drive = drive(&mut engine, at(0), 0);
    let hard_drive = Medium::new(MediumFamily::HardDrive, Tier::One);
    assert_eq!(engine.insert_medium(drive, 0, hard_drive.clone()), Err(hard_drive));
    assert!(engine.insert_medium(drive, 0, Medium::new(MediumFamily::Cd, Tier::Two)).is_ok());
    assert!(engine.insert_medium(drive, 1, Medium::new(MediumFamily::Floppy, Tier::Three)).is_ok());
}
