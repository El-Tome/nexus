//! Débit, placement des objets et énergie (spec 1.4, 2, 5.2).

mod common;

use common::*;
use nexus_engine::{Blocked, ExternalId, Medium, MediumFamily, Tier};

/// Lecteur d'entrée vide en 0, câble cuivre 1 de 1 à 3, lecteur avec une disquette en 4.
fn two_drives() -> (nexus_engine::Engine, nexus_engine::DeviceId, nexus_engine::DeviceId) {
    let mut engine = engine();
    let entry = drive(&mut engine, at(0), 0);
    copper(&mut engine, 1, 3, Tier::One);
    let storage = drive(&mut engine, at(4), 1);
    (engine, entry, storage)
}

#[test]
fn copper_tier_one_moves_ten_items_per_second() {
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
fn two_transfers_share_a_cable() {
    let (mut engine, entry, _) = two_drives();
    // Un second lecteur d'entrée branché sur le même câble, au-dessus du premier bloc.
    let other = drive(&mut engine, nexus_engine::Pos::new(1, 1, 0), 0);
    let other_chest = ExternalId(2);
    let mut chests = Chests::with(CHEST, STONE, 100);
    chests.items.insert((other_chest, DIRT), 100);
    engine.import(entry, CHEST, STONE, 100).unwrap();
    engine.import(other, other_chest, DIRT, 100).unwrap();

    run(&mut engine, &mut chests, 40);
    let stock = engine.network_stock(entry);
    assert_eq!(stock[&STONE], 10, "5 Mo/s chacun pendant 2 secondes");
    assert_eq!(stock[&DIRT], 10);
}

#[test]
fn items_into_the_entry_drive_itself_need_no_cable() {
    let mut engine = engine();
    let entry = drive(&mut engine, at(0), 1);
    let mut chests = Chests::with(CHEST, STONE, 100);
    let transfer = engine.import(entry, CHEST, STONE, 100).unwrap();
    let report = engine.tick(&mut chests);
    assert_eq!(report.moved, [(transfer, 100)]);
    assert_eq!(report.finished, [transfer]);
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
    engine.tick(&mut chests);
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
    engine.tick(&mut chests);
    assert_eq!(engine.device(high).unwrap().slots()[0].as_ref().unwrap().amount(STONE), 10);

    // Un peu de pierre aussi dans le lecteur bas, puis on en ressort 4 : elles viennent du bas.
    let mut medium = engine.take_medium(low, 0).unwrap();
    medium.insert(engine.balance(), STONE, 4);
    engine.insert_medium(low, 0, medium).unwrap();
    engine.export(high, CHEST, STONE, 4).unwrap();
    engine.tick(&mut chests);
    assert_eq!(engine.device(low).unwrap().slots()[0].as_ref().unwrap().amount(STONE), 0);
    assert_eq!(engine.device(high).unwrap().slots()[0].as_ref().unwrap().amount(STONE), 10);
}

#[test]
fn when_storage_is_full_items_stay_in_their_chest() {
    let mut engine = engine();
    let entry = drive(&mut engine, at(0), 1);
    let mut chests = Chests::with(CHEST, STONE, 600);
    let transfer = engine.import(entry, CHEST, STONE, 600).unwrap();
    run(&mut engine, &mut chests, 3);
    assert_eq!(chests.amount(CHEST, STONE), 600 - 512);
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
    engine.tick(&mut chests);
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
    let mut chests = Chests::with(CHEST, STONE, 50);
    engine.import(entry, CHEST, STONE, 50).unwrap();
    engine.tick(&mut chests);

    let target = ExternalId(7);
    chests.limit.insert(target, 20);
    let transfer = engine.export(entry, target, STONE, 50).unwrap();
    run(&mut engine, &mut chests, 3);
    assert_eq!(chests.amount(target, STONE), 20);
    assert_eq!(stored(&engine), 30);
    assert_eq!(engine.transfer(transfer).unwrap().blocked, Some(Blocked::NoRoom));
}
