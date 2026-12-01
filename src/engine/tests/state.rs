//! Sauvegarde et rechargement de l'état du moteur.

mod common;

use common::*;
use nexus_engine::{Balance, DeviceKind, Engine, SavedMedium, StateError, Tier};

#[test]
fn a_saved_world_reloads_identically_and_keeps_working() {
    let mut engine = engine();
    let pc = engine.place_device(at(0), DeviceKind::Pc).unwrap();
    engine.receive_energy(pc, 500);
    copper(&mut engine, 1, 3, Tier::Two);
    let storage = drive(&mut engine, at(4), 2);
    engine.set_priority(storage, 3);
    let mut chests = Chests::with(CHEST, STONE, 40);
    engine.import(storage, CHEST, STONE, 40).unwrap();
    run(&mut engine, &mut chests, 80);
    let network = engine.topology().network_of(pc).unwrap().id;

    let saved = engine.state();
    let mut reloaded = Engine::from_state(Balance::default(), saved.clone()).unwrap();
    assert_eq!(reloaded.state(), saved);
    assert_eq!(reloaded.topology().network_of(pc).unwrap().id, network);
    assert_eq!(reloaded.network_stock(storage)[&STONE], 40);

    // Les nouveaux appareils ne reprennent pas un identifiant déjà utilisé.
    let newcomer = reloaded.place_device(at(10), DeviceKind::DesktopDrive).unwrap();
    assert!(newcomer > storage);

    // Et le réseau rechargé fonctionne : on ressort la pierre.
    reloaded.export(storage, CHEST, STONE, 40).unwrap();
    run(&mut reloaded, &mut chests, 80);
    assert_eq!(chests.amount(CHEST, STONE), 40);
}

#[test]
fn a_save_with_too_many_media_gives_them_back() {
    let mut engine = engine();
    drive(&mut engine, at(0), 2);
    let mut saved = engine.state();
    let extra = SavedMedium { family: nexus_engine::MediumFamily::Cd, tier: Tier::One, contents: vec![(STONE, 9)] };
    saved.devices[0].slots.push(Some(extra.clone()));
    match Engine::from_state(Balance::default(), saved) {
        Err(StateError::TooManySlots(_, media)) => assert_eq!(media, [extra]),
        other => panic!("refus attendu, obtenu {other:?}"),
    }
}
