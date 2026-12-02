//! Les bornes Wi-Fi (spec 10) : un smartphone lié à un réseau y travaille à portée d'une borne.

mod common;

use common::*;
use nexus_engine::{Balance, DeviceKind, Engine, NetworkId, Pos, Tier};

#[test]
fn a_phone_works_in_range_of_a_powered_access_point_of_its_network() {
    let mut engine = engine();
    let ups = engine.place_device(at(0), DeviceKind::CreativeUps).unwrap();
    let near = engine.place_device(at(1), DeviceKind::AccessPoint(Tier::One)).unwrap();
    let pc = engine.place_device(at(2), DeviceKind::Pc).unwrap();
    // Une borne niveau 3 plus loin, au bout d'un câble qui part du PC.
    copper(&mut engine, 3, 10, Tier::One);
    let far = engine.place_device(at(11), DeviceKind::AccessPoint(Tier::Three)).unwrap();
    engine.tick(&mut Chests::default());
    let network = engine.network_id_of(pc).expect("le PC ancre le réseau");
    assert_eq!(engine.network_id_of(near), Some(network));
    assert_eq!(engine.network_id_of(far), Some(network));

    // 32 blocs autour de la borne niveau 1, 128 autour de la niveau 3 ; la plus proche sert.
    assert_eq!(engine.access_point_for(network, Pos::new(1, 0, 30)), Some(near));
    assert_eq!(engine.access_point_for(network, Pos::new(1, 0, 33)), Some(far), "hors de portée de la niveau 1");
    assert_eq!(engine.access_point_for(network, Pos::new(11, 100, 80)), None, "hors de portée de tout");
    // Un smartphone lié à un autre réseau n'y travaille pas.
    assert_eq!(engine.access_point_for(NetworkId(network.0 + 1), Pos::new(1, 0, 0)), None);

    // Rechargé, le réseau garde son identifiant : le smartphone reste lié.
    let mut reloaded = Engine::from_state(Balance::default(), engine.state()).unwrap();
    reloaded.tick(&mut Chests::default());
    assert_eq!(reloaded.access_point_for(network, Pos::new(1, 0, 30)), Some(near));

    // Sans énergie, une borne ne couvre rien.
    engine.remove_device(ups);
    run(&mut engine, &mut Chests::default(), 2);
    assert_eq!(engine.access_point_for(network, Pos::new(1, 0, 30)), None);
}

#[test]
fn the_terminal_works_through_an_access_point() {
    let mut engine = engine();
    let drive = drive(&mut engine, at(0), 1);
    engine.place_device(at(1), DeviceKind::CreativeUps).unwrap();
    engine.place_device(at(2), DeviceKind::Pc).unwrap();
    let access_point = engine.place_device(at(3), DeviceKind::AccessPoint(Tier::Two)).unwrap();
    engine.tick(&mut Chests::default());
    assert_eq!(engine.put_now(access_point, STONE, 10), 10);
    assert_eq!(engine.take_now(access_point, STONE, 4), 4);
    assert_eq!(stored(&engine), 6);
    let _ = drive;
}
