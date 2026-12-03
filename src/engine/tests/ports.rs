//! Ports d'entrée et de sortie (spec 9.1).

mod common;

use common::*;
use nexus_engine::{
    DeviceId, DeviceKind, Engine, ExternalId, FilterRule, MatchMode, PortFilter, ResourceKey, Side, Tier,
};

const OTHER: ExternalId = ExternalId(2);
const GOLD: ResourceKey = ResourceKey(3);

/// Un lecteur avec deux disquettes en 0, du cuivre 1 en 1, un port en 2 qui regarde `CHEST`, et
/// une réserve d'énergie qui tient le temps du test.
fn network(kind: DeviceKind) -> (Engine, DeviceId, DeviceId) {
    let mut engine = engine();
    let storage = drive(&mut engine, at(0), 2);
    copper(&mut engine, 1, 1, Tier::Two);
    let port = engine.place_port(at(2), kind, Side::East).unwrap();
    engine.set_port_target(port, Some(CHEST));
    engine.place_device(at(3), DeviceKind::CreativeUps).unwrap();
    engine.tick(&mut Chests::default());
    (engine, storage, port)
}

fn exact(key: ResourceKey) -> Option<FilterRule> {
    Some(FilterRule { key, mode: MatchMode::Exact })
}

#[test]
fn an_import_port_empties_its_chest_into_the_network() {
    let (mut engine, storage, _) = network(DeviceKind::ImportPort(Tier::One));
    let mut chests = Chests::with(CHEST, STONE, 100);
    chests.items.insert((CHEST, DIRT), 40);
    run(&mut engine, &mut chests, 200);
    assert_eq!(chests.total(), 0);
    assert_eq!(engine.network_amount(storage, STONE), 100);
    assert_eq!(engine.network_amount(storage, DIRT), 40);
}

#[test]
fn a_tier_one_port_moves_32_items_per_second() {
    let (mut engine, storage, _) = network(DeviceKind::ImportPort(Tier::One));
    let mut chests = Chests::with(CHEST, STONE, 1_000);
    // Le port trouve son travail, puis attend sa part de bande passante : une seconde de
    // marche après ce démarrage.
    run(&mut engine, &mut chests, 5);
    let before = engine.network_amount(storage, STONE);
    run(&mut engine, &mut chests, 20);
    assert_eq!(engine.network_amount(storage, STONE) - before, 32);
}

#[test]
fn a_whitelist_takes_only_its_items_and_a_blacklist_everything_else() {
    let (mut engine, storage, port) = network(DeviceKind::ImportPort(Tier::Three));
    let mut chests = Chests::with(CHEST, STONE, 10);
    chests.items.insert((CHEST, DIRT), 10);
    engine.set_port(port, Side::East, PortFilter::new(true, [exact(DIRT)]));
    run(&mut engine, &mut chests, 60);
    assert_eq!((engine.network_amount(storage, STONE), engine.network_amount(storage, DIRT)), (0, 10));

    chests.items.insert((CHEST, DIRT), 10);
    chests.items.insert((CHEST, GOLD), 10);
    engine.set_port(port, Side::East, PortFilter::new(false, [exact(DIRT)]));
    run(&mut engine, &mut chests, 60);
    assert_eq!(chests.amount(CHEST, DIRT), 10, "la liste noire garde la terre");
    assert_eq!(chests.amount(CHEST, STONE) + chests.amount(CHEST, GOLD), 0);
}

#[test]
fn a_rule_can_match_more_than_its_own_item() {
    let (mut engine, storage, port) = network(DeviceKind::ImportPort(Tier::Three));
    // Dans les coffres de test, « même mod » veut dire « même parité » : la pierre (1) et l'or (3).
    let mut chests = Chests::with(CHEST, GOLD, 10);
    chests.items.insert((CHEST, DIRT), 10);
    engine.set_port(port, Side::East, PortFilter::new(true, [Some(FilterRule { key: STONE, mode: MatchMode::Mod })]));
    run(&mut engine, &mut chests, 60);
    assert_eq!((engine.network_amount(storage, GOLD), chests.amount(CHEST, DIRT)), (10, 10));
}

#[test]
fn an_export_port_pushes_its_items_in_turn_until_the_chest_is_full() {
    let (mut engine, storage, port) = network(DeviceKind::ExportPort(Tier::Three));
    engine.put_back(storage, STONE, 50);
    engine.put_back(storage, DIRT, 50);
    engine.put_back(storage, GOLD, 50);
    engine.set_port(port, Side::East, PortFilter::new(true, [exact(STONE), None, exact(DIRT)]));
    let mut chests = Chests::default();
    chests.limit.insert(CHEST, 70);
    run(&mut engine, &mut chests, 200);
    assert_eq!(chests.total(), 70, "il s'arrête quand le coffre est plein");
    assert_eq!(chests.amount(CHEST, GOLD), 0, "l'or n'est pas dans ses cases");
    assert!(chests.amount(CHEST, STONE) > 0 && chests.amount(CHEST, DIRT) > 0);
    assert_eq!(stored(&engine) + chests.total(), 150);
}

#[test]
fn an_export_port_without_items_does_nothing() {
    let (mut engine, storage, _) = network(DeviceKind::ExportPort(Tier::One));
    engine.put_back(storage, STONE, 50);
    let mut chests = Chests::default();
    run(&mut engine, &mut chests, 100);
    assert_eq!(chests.total(), 0);
}

#[test]
fn an_idle_port_slows_down_to_once_per_second_then_wakes_up() {
    let (mut engine, storage, port) = network(DeviceKind::ImportPort(Tier::One));
    let mut chests = Chests::default();
    run(&mut engine, &mut chests, 100);
    assert_eq!(engine.device(port).unwrap().port().unwrap().idle_delay(), 20);
    assert!(engine.transfers().next().is_none(), "pas de transfert, donc pas de bande passante");

    // Des objets arrivent : il les voit au plus une seconde après, puis reprend sa cadence.
    chests.items.insert((CHEST, STONE), 5);
    run(&mut engine, &mut chests, 40);
    assert_eq!(engine.network_amount(storage, STONE), 5);
    assert_eq!(chests.total(), 0);
}

#[test]
fn a_full_network_stops_the_import_port_without_losing_anything() {
    let (mut engine, _, port) = network(DeviceKind::ImportPort(Tier::Three));
    // Deux disquettes niveau 1 : 1 024 objets en tout.
    let mut chests = Chests::with(CHEST, STONE, 2_000);
    run(&mut engine, &mut chests, 200);
    assert_eq!(stored(&engine), 1_024);
    assert_eq!(chests.amount(CHEST, STONE), 2_000 - 1_024);
    assert!(engine.device(port).unwrap().port().unwrap().transfer().is_none(), "plus de place : il rend la main");
}

#[test]
fn a_port_without_a_target_or_energy_waits() {
    let mut engine = engine();
    let storage = drive(&mut engine, at(0), 1);
    let port = engine.place_port(at(1), DeviceKind::ImportPort(Tier::One), Side::East).unwrap();
    let mut chests = Chests::with(CHEST, STONE, 10);
    chests.items.insert((OTHER, STONE), 10);
    run(&mut engine, &mut chests, 40);
    assert_eq!(chests.total(), 20, "pas encore d'inventaire visé");

    engine.set_port_target(port, Some(OTHER));
    engine.receive_energy(storage, 1_000);
    run(&mut engine, &mut chests, 40);
    assert_eq!(chests.amount(OTHER, STONE), 0);
    assert_eq!(chests.amount(CHEST, STONE), 10);
}

#[test]
fn ports_keep_their_side_and_filter_across_a_reload() {
    let (mut engine, _, port) = network(DeviceKind::ExportPort(Tier::Two));
    let filter = PortFilter::new(true, [exact(STONE), Some(FilterRule { key: DIRT, mode: MatchMode::Tag("minecraft:dirt".into()) })]);
    engine.set_port(port, Side::Up, filter.clone());
    let saved = engine.state();
    let reloaded = Engine::from_state(nexus_engine::Balance::default(), saved.clone()).unwrap();
    assert_eq!(reloaded.state(), saved);
    let reloaded_port = reloaded.device(port).unwrap().port().unwrap();
    assert_eq!((reloaded_port.face(), reloaded_port.filter()), (Side::Up, &filter));
}

#[test]
fn an_export_port_also_pushes_the_items_of_its_mod_or_tag_rules() {
    let (mut engine, storage, port) = network(DeviceKind::ExportPort(Tier::Three));
    engine.put_back(storage, STONE, 20);
    engine.put_back(storage, DIRT, 20);
    engine.put_back(storage, GOLD, 20);
    // Une case « mod » : la couche de jeu donne les objets connus qui en sont (ici pierre et
    // terre) ; le moteur les pousse, pas l'or.
    let rule = Some(FilterRule { key: STONE, mode: MatchMode::Mod });
    engine.set_port(port, Side::East, PortFilter::new(true, [rule]));
    engine.set_port_candidates(port, vec![STONE, DIRT]);
    let mut chests = Chests::default();
    run(&mut engine, &mut chests, 200);
    assert_eq!((chests.amount(CHEST, STONE), chests.amount(CHEST, DIRT), chests.amount(CHEST, GOLD)), (20, 20, 0));
    assert_eq!(stored(&engine) + chests.total(), 60);
}
