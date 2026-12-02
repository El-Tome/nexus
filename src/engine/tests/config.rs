//! L'équilibrage en texte : `balance.toml`, les fichiers JSON des data packs, et un équilibrage
//! changé en pleine partie.

mod common;

use common::*;
use nexus_engine::{
    Balance, CableKind, DeviceId, DeviceKind, Engine, Medium, MediumFamily, Pos, ServerKind, Side, Tier, Value,
    parse_json, parse_toml,
};

fn applied(text: &str) -> (Balance, Vec<String>) {
    let parsed = parse_toml(text);
    let mut balance = Balance::default();
    let mut warnings = parsed.warnings;
    warnings.extend(balance.apply(&parsed.entries));
    (balance, warnings)
}

#[test]
fn the_default_file_changes_nothing_and_lists_every_key() {
    let file = Balance::default().to_toml();
    let (balance, warnings) = applied(&file);
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(balance, Balance::default());

    // Chaque clé y est, en commentaire ; décommentées, elles redonnent les valeurs par défaut.
    let uncommented: String = file
        .lines()
        .map(|line| match line.strip_prefix("# ") {
            Some(rest) if rest.contains(" = ") && !rest.contains(':') => rest,
            _ => line,
        })
        .collect::<Vec<_>>()
        .join("\n");
    let parsed = parse_toml(&uncommented);
    let keys: Vec<String> = parsed.entries.iter().map(|entry| entry.key.clone()).collect();
    assert_eq!(keys, Balance::keys());
    let (balance, warnings) = applied(&uncommented);
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(balance, Balance::default());
}

#[test]
fn a_file_changes_the_values_it_names() {
    let (balance, warnings) = applied(
        r#"
        # Un commentaire.
        bundle.max_length = 32   # après une valeur aussi

        [copper.tier_1]
        bandwidth = 1_000
        "max_length" = 0x20

        [media.ssd]
        tier_3 = { capacity = 100_000_000, max_types = 256 }

        [port]
        tier_2.speed = +200
        power = { idle = 1, active = 8 }
        "#,
    );
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(balance.bundle_max_length, 32);
    assert_eq!((balance.copper[0].bandwidth, balance.copper[0].max_length), (1_000, 32));
    assert_eq!(balance.medium(MediumFamily::Ssd, Tier::Three).capacity, 100_000_000);
    assert_eq!(balance.medium(MediumFamily::Ssd, Tier::Three).max_types, 256);
    assert_eq!(balance.port_machines[1].speed, 200);
    assert_eq!((balance.port_power.idle, balance.port_power.active), (1, 8));
    // Le reste garde sa valeur.
    assert_eq!(balance.copper[1], Balance::default().copper[1]);
}

#[test]
fn bad_lines_are_reported_and_skipped() {
    let (balance, warnings) = applied(
        r#"
        [copper.tier_1]
        bandwidth = 0
        max_length = 99999999999
        speed = 5
        [copper.tier_2]
        bandwidth = 1.5
        max_length = "long"
        nonsense
        [[switch]]
        ports = 4
        [fiber.tier_1]
        bandwidth = [1,
            2]
        [fiber.tier_2]
        bandwidth = 50
        bandwidth = 60
        "#,
    );
    let expected = [
        "ligne 9 : « clé = valeur » attendu",
        "ligne 10 : les tableaux de tables ne sont pas lus",
        "ligne 17 : fiber.tier_2.bandwidth est déjà donnée plus haut : la dernière valeur l'emporte",
        "ligne 3 : copper.tier_1.bandwidth : 0 est sous le minimum, 1",
        "ligne 4 : copper.tier_1.max_length : 99999999999 dépasse le maximum, 4294967295",
        "ligne 5 : copper.tier_1.speed : clé inconnue",
        "ligne 7 : copper.tier_2.bandwidth : un entier est attendu, pas un nombre à virgule",
        "ligne 8 : copper.tier_2.max_length : un entier est attendu, pas du texte",
        "ligne 13 : fiber.tier_1.bandwidth : un entier est attendu, pas un tableau",
    ];
    assert_eq!(warnings, expected);
    // Ce qui est valable s'applique quand même ; le tableau sur deux lignes n'a pas fait dérailler
    // la suite.
    assert_eq!(balance.fiber[1], 60);
    assert_eq!(balance.copper[0], Balance::default().copper[0]);
    assert_eq!(balance.switches, Balance::default().switches);
}

#[test]
fn a_data_pack_file_uses_the_same_keys() {
    let parsed = parse_json(
        r#"{
            "copper": {"tier_1": {"bandwidth": 20}},
            "switch.tier_1.ports": 12,
            "energy": {"buffer": 5000, "unit": "FE"},
            "pc": {"speed": 1.5}
        }"#,
    )
    .unwrap();
    let mut balance = Balance::default();
    let warnings = balance.apply(&parsed.entries);
    assert_eq!(balance.copper[0].bandwidth, 20);
    assert_eq!(balance.switches[0].ports, 12);
    assert_eq!(balance.energy_buffer, 5_000);
    assert_eq!(
        warnings,
        [
            "ligne 4 : energy.unit : clé inconnue",
            "ligne 5 : pc.speed : un entier est attendu, pas un nombre à virgule",
        ]
    );
    assert_eq!(parsed.entries[0].value, Value::Integer(20));
}

#[test]
fn a_broken_data_pack_file_is_refused_whole() {
    assert_eq!(parse_json("{\"copper\": {\"tier_1\": 3,}\n}").unwrap_err(), "ligne 1 : « \" » attendu, « } » trouvé");
    assert_eq!(parse_json("[1, 2]").unwrap_err(), "ligne 1 : un objet JSON est attendu");
    assert_eq!(parse_json("{\"a\": 1}\n{").unwrap_err(), "ligne 2 : texte en trop après l'objet");
    let deep = format!("{}{}", "{\"a\":".repeat(100), "}".repeat(100));
    assert!(parse_json(&deep).is_err());
}

// --- En pleine partie --------------------------------------------------------------------------

/// Une baie avec un disque dur, du cuivre jusqu'à un lecteur de bureau qui importe de la pierre ;
/// un onduleur créatif tient l'énergie.
fn importing(balance: Balance) -> (Engine, nexus_engine::TransferId) {
    let mut engine = Engine::new(balance);
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    engine.place_device(at(-1), DeviceKind::CreativeUps).unwrap();
    let media = vec![Some(Medium::new(MediumFamily::HardDrive, Tier::One)), None, None, None];
    engine.insert_server(rack, 0, ServerKind::Storage, media).unwrap();
    copper(&mut engine, 1, 3, Tier::One);
    let drive = engine.place_device(at(4), DeviceKind::DesktopDrive).unwrap();
    engine.tick(&mut Chests::default());
    let transfer = engine.import(drive, CHEST, STONE, 1_000_000).unwrap();
    (engine, transfer)
}

#[test]
fn a_new_balance_reaches_cables_and_machines_already_working() {
    let (mut engine, transfer) = importing(Balance::default());
    let mut chests = Chests::with(CHEST, STONE, 1_000_000);
    run(&mut engine, &mut chests, 10);
    let before = engine.transfer(transfer).unwrap().bandwidth.expect("au travail");

    // Le lecteur va deux fois plus vite et prend 4 Mo/s, mais le cuivre 1 n'en offre plus que 3.
    let mut balance = Balance::default();
    balance.desktop_drive_machine.speed *= 2;
    balance.desktop_drive_machine.bandwidth = 4;
    balance.copper[0].bandwidth = 3;
    engine.set_balance(balance);
    run(&mut engine, &mut chests, 10);
    let after = engine.transfer(transfer).unwrap().bandwidth.expect("au travail");
    assert_eq!((after.demand, after.granted), (4 * 1_024, 3 * 1_024));
    assert_eq!(after.speed, before.speed * 2);
    assert_eq!(chests.total() + stored(&engine), 1_000_000, "rien ne se perd");
}

#[test]
fn a_smaller_medium_keeps_what_it_holds() {
    let (mut engine, transfer) = importing(Balance::default());
    let mut chests = Chests::with(CHEST, STONE, 1_000_000);
    run(&mut engine, &mut chests, 40);
    let held = stored(&engine);
    assert!(held > 0);

    let mut balance = Balance::default();
    balance.media[MediumFamily::HardDrive.index()][0].capacity = 1;
    engine.set_balance(balance);
    run(&mut engine, &mut chests, 40);
    assert_eq!(stored(&engine), held, "plus rien n'entre, rien ne sort");
    assert!(engine.transfer(transfer).unwrap().blocked.is_some());
    assert_eq!(chests.total() + held, 1_000_000);
}

#[test]
fn shorter_cables_and_fewer_strands_cut_the_network_until_the_values_come_back() {
    let mut engine = engine();
    let switch = engine.place_device(at(0), DeviceKind::Switch(Tier::One)).unwrap();
    for x in 1..=6 {
        engine.place_cable(at(x), CableKind::Bundle(Side::West)).unwrap();
    }
    let drives: Vec<DeviceId> = [1, 3, 5].into_iter().map(|x| engine.place_device(Pos::new(x, 1, 0), DeviceKind::DesktopDrive).unwrap()).collect();
    let rack = engine.place_device(at(-2), DeviceKind::Rack).unwrap();
    copper(&mut engine, -1, -1, Tier::One);
    let joined = |engine: &mut Engine, device| {
        let topology = engine.topology();
        topology.network_index(rack) == topology.network_index(device)
    };
    assert!(drives.iter().all(|&drive| joined(&mut engine, drive)));

    let mut balance = Balance::default();
    balance.switches[0].ports = 2;
    balance.bundle_max_length = 4;
    engine.set_balance(balance);
    assert_eq!(drives.iter().map(|&drive| joined(&mut engine, drive)).collect::<Vec<_>>(), [true, true, false]);
    assert_eq!(engine.topology().out_of_range(), [at(5), at(6)].as_slice());

    engine.set_balance(Balance::default());
    assert!(drives.iter().all(|&drive| joined(&mut engine, drive)));
    assert!(joined(&mut engine, switch));
}

#[test]
fn a_smaller_energy_buffer_keeps_the_network_paying_its_bill() {
    let mut engine = engine();
    let pc = engine.place_device(at(0), DeviceKind::Pc).unwrap();
    let drive = engine.place_device(at(1), DeviceKind::DesktopDrive).unwrap();
    engine.receive_energy(pc, 1_000);
    engine.receive_energy(drive, 1_000);
    run(&mut engine, &mut Chests::default(), 5);

    let mut balance = Balance { energy_buffer: 100, ..Balance::default() };
    balance.pc_power.idle = 10;
    engine.set_balance(balance);
    assert!(engine.device(pc).unwrap().energy() <= 100);
    // Les vérifications du moteur (réserve égale à la somme des tampons, consommations à jour)
    // tournent à chaque tick en debug.
    run(&mut engine, &mut Chests::default(), 30);
    assert!(engine.device(pc).unwrap().energy() + engine.device(drive).unwrap().energy() < 200);
}

#[test]
fn differences_name_the_keys_that_changed() {
    let mut balance = Balance::default();
    assert!(balance.differences(&Balance::default()).is_empty());
    balance.bundle_max_length = 10;
    balance.port_power.active = 9;
    assert_eq!(
        Balance::default().differences(&balance),
        [("bundle.max_length".to_owned(), 64, 10), ("port.power.active".to_owned(), 4, 9)]
    );
}
