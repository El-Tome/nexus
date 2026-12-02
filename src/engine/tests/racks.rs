//! Baies et serveurs de stockage (spec 6).

mod common;

use common::*;
use nexus_engine::{
    Balance, DeviceKind, Engine, Medium, MediumFamily, ServerKind, SERVER_SLOT_MEDIA, Tier,
};

fn hard_drive_with(engine: &Engine, amount: u128) -> Medium {
    let mut medium = Medium::new(MediumFamily::HardDrive, Tier::One);
    medium.insert(engine.balance(), STONE, amount);
    medium
}

/// Une baie alimentée en 0.
fn rack(engine: &mut Engine, kind: DeviceKind) -> nexus_engine::DeviceId {
    let rack = engine.place_device(at(0), kind).unwrap();
    engine.receive_energy(rack, 1_000);
    rack
}

#[test]
fn a_storage_server_brings_its_media_to_the_network() {
    let mut engine = engine();
    let rack = rack(&mut engine, DeviceKind::Rack);
    let media = vec![Some(hard_drive_with(&engine, 100)), None, Some(Medium::new(MediumFamily::Ssd, Tier::One))];
    engine.insert_server(rack, 1, ServerKind::Storage, media).unwrap();
    assert_eq!(engine.network_stock(rack)[&STONE], 100);

    // Le serveur a 4 supports : la 4e place est libre, la 5e n'existe pas.
    let base = SERVER_SLOT_MEDIA;
    assert!(engine.insert_medium(rack, base + 3, Medium::new(MediumFamily::Cd, Tier::One)).is_ok());
    assert!(engine.insert_medium(rack, base + 4, Medium::new(MediumFamily::Cd, Tier::One)).is_err());
    assert!(engine.insert_medium(rack, 0, Medium::new(MediumFamily::Cd, Tier::One)).is_err(), "pas de serveur en 0");
    assert!(engine.insert_server(rack, 1, ServerKind::Storage, Vec::new()).is_err(), "emplacement pris");
    assert!(engine.insert_server(rack, 4, ServerKind::Storage, Vec::new()).is_err(), "la baie a 4 emplacements");

    let nexus_engine::RemovedServer { kind, media, .. } = engine.take_server(rack, 1).unwrap();
    assert_eq!(kind, ServerKind::Storage);
    assert_eq!(media.len(), 4);
    assert_eq!(media[0].as_ref().unwrap().amount(STONE), 100);
    assert!(media[3].is_some());
    assert!(engine.network_stock(rack).is_empty());
}

#[test]
fn an_advanced_server_holds_eight_media_in_a_large_rack() {
    let mut engine = engine();
    let rack = rack(&mut engine, DeviceKind::LargeRack);
    let media: Vec<Option<Medium>> = (0..8).map(|_| Some(hard_drive_with(&engine, 10))).collect();
    engine.insert_server(rack, 7, ServerKind::AdvancedStorage, media).unwrap();
    assert_eq!(engine.network_stock(rack)[&STONE], 80);
    let too_many: Vec<Option<Medium>> = (0..5).map(|_| None).collect();
    assert!(engine.insert_server(rack, 0, ServerKind::Storage, too_many).is_err());
}

#[test]
fn breaking_a_rack_returns_its_servers_with_their_media() {
    let mut engine = engine();
    let rack = rack(&mut engine, DeviceKind::Rack);
    engine.insert_server(rack, 0, ServerKind::Storage, vec![Some(hard_drive_with(&engine, 5))]).unwrap();
    engine.insert_server(rack, 2, ServerKind::Storage, vec![None, Some(hard_drive_with(&engine, 7))]).unwrap();
    let removed = engine.remove_device(rack).unwrap();
    assert!(removed.media.is_empty());
    let kept: Vec<u128> = removed
        .servers
        .iter()
        .map(|server| server.media.iter().flatten().map(Medium::used).sum())
        .collect();
    assert_eq!(kept, [5, 7]);
    assert!(removed.servers[1].media[1].is_some(), "chaque support garde sa place");
}

#[test]
fn racks_and_their_servers_survive_a_reload() {
    let mut engine = engine();
    let rack = rack(&mut engine, DeviceKind::LargeRack);
    engine.insert_server(rack, 3, ServerKind::AdvancedStorage, vec![None, None, Some(hard_drive_with(&engine, 9))]).unwrap();
    let saved = engine.state();
    let mut reloaded = Engine::from_state(Balance::default(), saved.clone()).unwrap();
    assert_eq!(reloaded.state(), saved);
    assert_eq!(reloaded.network_stock(rack)[&STONE], 9);
    assert_eq!(reloaded.device(rack).unwrap().servers()[3], Some(ServerKind::AdvancedStorage));
}

#[test]
fn a_desktop_drive_has_no_server_slots() {
    let mut engine = engine();
    let drive = drive(&mut engine, at(0), 0);
    assert!(engine.insert_server(drive, 0, ServerKind::Storage, Vec::new()).is_err());
}
