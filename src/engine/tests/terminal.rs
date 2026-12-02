//! Opérations immédiates du terminal et journal du stock (spec 10).

mod common;

use common::*;
use nexus_engine::{DeviceKind, Engine, Tier};

/// Un PC alimenté en 0, du cuivre de 1 à 2, un lecteur avec deux disquettes en 3.
fn pc_and_drive() -> (Engine, nexus_engine::DeviceId, nexus_engine::DeviceId) {
    let mut engine = engine();
    let pc = engine.place_device(at(0), DeviceKind::Pc).unwrap();
    engine.receive_energy(pc, 1_000);
    copper(&mut engine, 1, 2, Tier::One);
    let storage = drive(&mut engine, at(3), 2);
    engine.tick(&mut Chests::default());
    (engine, pc, storage)
}

#[test]
fn a_terminal_moves_a_stack_at_once_then_keeps_its_machine_pace() {
    let (mut engine, pc, storage) = pc_and_drive();
    assert_eq!(engine.put_now(pc, STONE, 200), 64, "une pile d'avance");
    assert_eq!(engine.put_now(pc, STONE, 200), 0, "puis il faut attendre");
    run(&mut engine, &mut Chests::default(), 10);
    assert_eq!(engine.put_now(pc, STONE, 200), 32, "64 objets/s : 32 en une demi-seconde");
    assert_eq!(engine.network_amount(storage, STONE), 96);

    run(&mut engine, &mut Chests::default(), 20);
    assert_eq!(engine.take_now(pc, STONE, 100), 64);
    assert_eq!(engine.network_amount(pc, STONE), 32);
    assert_eq!(stored(&engine), 32, "rien ne se crée ni ne se perd");
}

#[test]
fn the_stock_journal_lists_what_changed_until_the_networks_change() {
    let (mut engine, pc, _) = pc_and_drive();
    let cursor = engine.stock_cursor();
    engine.put_now(pc, STONE, 5);
    engine.put_now(pc, DIRT, 5);
    engine.put_now(pc, STONE, 5);
    assert_eq!(engine.stock_changes(cursor), Some(vec![STONE, DIRT]));

    let later = engine.stock_cursor();
    assert_eq!(engine.stock_changes(later), Some(vec![]));
    engine.trim_stock_journal(Some(later));
    assert_eq!(engine.stock_changes(cursor), None, "oublié : il faut tout relire");

    engine.place_cable(at(10), nexus_engine::CableKind::Copper(Tier::One)).unwrap();
    engine.tick(&mut Chests::default());
    assert_eq!(engine.stock_changes(later), None, "les réseaux ont changé");
}

#[test]
fn an_unpowered_terminal_does_nothing_but_the_stock_stays_readable() {
    let mut engine = engine();
    let pc = engine.place_device(at(0), DeviceKind::Pc).unwrap();
    let storage = drive(&mut engine, at(1), 1);
    let mut floppy = engine.take_medium(storage, 0).unwrap();
    floppy.insert(engine.balance(), STONE, 7);
    engine.insert_medium(storage, 0, floppy).unwrap();
    engine.tick(&mut Chests::default());
    // Le lecteur a de l'énergie, le PC aussi par la réserve commune : on la vide.
    for _ in 0..2_000 {
        engine.tick(&mut Chests::default());
    }
    assert!(!engine.device(pc).unwrap().powered());
    assert_eq!(engine.take_now(pc, STONE, 7), 0);
    assert_eq!(engine.network_amount(pc, STONE), 7);
}

/// Un même objet éparpillé sur 128 disquettes (deux grandes baies) reste un seul type : une
/// seule ligne de stock, une seule quantité, et un retrait puise dans plusieurs supports.
#[test]
fn one_type_spread_over_many_media_is_one_stock_line() {
    use nexus_engine::{Medium, MediumFamily, Pos, ServerKind};
    let mut engine = engine();
    let pc = engine.place_device(at(0), DeviceKind::Pc).unwrap();
    engine.receive_energy(pc, 1_000);
    copper(&mut engine, 1, 3, Tier::One);
    let racks: Vec<_> = [2, 3]
        .into_iter()
        .map(|x| {
            let rack = engine.place_device(Pos::new(x, 1, 0), DeviceKind::LargeRack).unwrap();
            engine.receive_energy(rack, 1_000);
            for server in 0..8 {
                let media = (0..8)
                    .map(|_| {
                        let mut floppy = Medium::new(MediumFamily::Floppy, Tier::One);
                        floppy.insert(engine.balance(), STONE, 10);
                        Some(floppy)
                    })
                    .collect();
                engine.insert_server(rack, server, ServerKind::AdvancedStorage, media).unwrap();
            }
            rack
        })
        .collect();
    engine.tick(&mut Chests::default());

    let holding = |engine: &Engine| {
        engine.devices().flat_map(|(_, device)| device.slots().iter().flatten()).filter(|m| m.amount(STONE) > 0).count()
    };
    assert_eq!(holding(&engine), 128);
    let stock = engine.network_stock(pc);
    assert_eq!(stock.len(), 1, "un seul type, quel que soit le nombre de supports");
    assert_eq!(stock[&STONE], 1_280);
    assert_eq!(engine.network_amount(racks[1], STONE), 1_280);

    // 64 objets d'un coup : il faut vider 6 disquettes et entamer une 7e.
    assert_eq!(engine.take_now(pc, STONE, 64), 64);
    assert_eq!(engine.network_amount(pc, STONE), 1_216);
    assert_eq!(holding(&engine), 122);
}
