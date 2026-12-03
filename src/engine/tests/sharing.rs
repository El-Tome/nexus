//! Le partage entre amis (spec 11.2) : deux réseaux reliés par leurs serveurs réseau se prêtent
//! des objets, des machines et des cœurs, sans jamais rien créer ni perdre.

mod common;

use std::collections::BTreeSet;

use common::*;
use nexus_engine::{
    Balance, DeviceId, DeviceKind, Engine, ItemShare, LinkError, Medium, MediumFamily, NetworkId, Part, Pos, Processor,
    Program, ProgramKind, RamStick, ResourceKey, ServerKind, ShareEvent, Shares, Stall, Tier,
};

const LOG: ResourceKey = ResourceKey(10);
const PLANK: ResourceKey = ResourceKey(11);

/// Un réseau : une baie (serveur réseau, et ce qu'on lui donne), un onduleur créatif, un PC.
struct Base {
    rack: DeviceId,
    pc: DeviceId,
    x: i32,
}

fn base(engine: &mut Engine, x: i32, servers: Vec<(ServerKind, Vec<Option<Medium>>)>, compute: Option<Vec<Option<Part>>>) -> Base {
    let rack = engine.place_device(Pos::new(x, 0, 0), DeviceKind::Rack).unwrap();
    engine.insert_server(rack, 0, ServerKind::Network, Vec::new()).unwrap();
    for (index, (kind, media)) in servers.into_iter().enumerate() {
        engine.insert_server(rack, 1 + index, kind, media).unwrap();
    }
    if let Some(parts) = compute {
        engine.insert_compute_server(rack, 3, parts).unwrap();
    }
    engine.place_device(Pos::new(x + 1, 0, 0), DeviceKind::CreativeUps).unwrap();
    let pc = engine.place_device(Pos::new(x + 2, 0, 0), DeviceKind::Pc).unwrap();
    Base { rack, pc, x }
}

fn disk(contents: &[(ResourceKey, u128)]) -> Vec<Option<Medium>> {
    vec![Some(Medium::with_contents(MediumFamily::HardDrive, Tier::One, contents.iter().copied()))]
}

fn id(engine: &Engine, base: &Base) -> NetworkId {
    engine.network_id_of(base.pc).expect("la baie ancre le réseau")
}

fn own(engine: &Engine, base: &Base, key: ResourceKey) -> u128 {
    engine
        .devices()
        .filter(|(device, _)| engine.network_id_of(*device) == engine.network_id_of(base.pc))
        .flat_map(|(_, device)| device.slots().iter().flatten().map(move |medium| medium.amount(key)))
        .sum()
}

#[test]
fn shared_items_are_seen_and_taken_within_their_cap() {
    let mut engine = engine();
    let a = base(&mut engine, 0, vec![(ServerKind::Storage, disk(&[(STONE, 100), (DIRT, 7)]))], None);
    let b = base(&mut engine, 100, vec![(ServerKind::Storage, disk(&[]))], None);
    engine.tick(&mut Chests::default());
    let (ida, idb) = (id(&engine, &a), id(&engine, &b));
    assert_eq!(engine.link_networks(ida, ida), Err(LinkError::SameNetwork));
    let link = engine.link_networks(ida, idb).unwrap();
    assert_eq!(engine.link_networks(idb, ida), Err(LinkError::AlreadyLinked));
    let shares = Shares { items: vec![ItemShare { key: STONE, write: false, cap: Some(50) }], ..Shares::default() };
    assert!(engine.set_shares(link, ida, shares));
    engine.tick(&mut Chests::default());

    // B voit 50 pierres sur 100, pas la terre ; A ne voit rien de B.
    assert_eq!(engine.network_amount(b.pc, STONE), 50);
    assert_eq!(engine.network_stock(b.pc).get(&STONE), Some(&50));
    assert_eq!(engine.network_amount(b.pc, DIRT), 0);
    assert_eq!(engine.network_amount(a.pc, STONE), 100);

    // B en prend 30 : elles sortent de chez A, et le journal le note.
    assert_eq!(engine.take_now(b.pc, STONE, 30), 30);
    assert_eq!(own(&engine, &a, STONE), 70);
    let entry = *engine.link(link).unwrap().journal.back().unwrap();
    assert_eq!((entry.by, entry.event, entry.key, entry.amount), (idb, ShareEvent::Took, STONE, 30));
    // En lecture seule, B les range chez lui, jamais chez A.
    assert_eq!(engine.put_back(b.pc, STONE, 30), 30);
    assert_eq!((own(&engine, &a, STONE), own(&engine, &b, STONE)), (70, 30));

    // Sans serveur réseau chez B, le lien ne vaut plus rien.
    engine.take_server(b.rack, 0).unwrap();
    engine.tick(&mut Chests::default());
    assert_eq!(engine.network_amount(b.pc, STONE), 30);
}

#[test]
fn a_writable_share_takes_what_the_friend_cannot_keep() {
    let mut engine = engine();
    let a = base(&mut engine, 0, vec![(ServerKind::Storage, disk(&[(DIRT, 1)]))], None);
    // B n'a aucun stockage.
    let b = base(&mut engine, 100, Vec::new(), None);
    engine.tick(&mut Chests::default());
    let link = engine.link_networks(id(&engine, &a), id(&engine, &b)).unwrap();
    let shares = Shares { items: vec![ItemShare { key: DIRT, write: true, cap: Some(6) }], ..Shares::default() };
    engine.set_shares(link, id(&engine, &a), shares);
    engine.tick(&mut Chests::default());
    // Jusqu'au plafond : 6 terres chez A au plus.
    assert_eq!(engine.put_back(b.pc, DIRT, 10), 5);
    assert_eq!(own(&engine, &a, DIRT), 6);
    let entry = *engine.link(link).unwrap().journal.back().unwrap();
    assert_eq!((entry.event, entry.amount), (ShareEvent::Stored, 5));
    // La pierre n'est pas partagée : rien ne passe.
    assert_eq!(engine.put_back(b.pc, STONE, 3), 0);
}

/// A prête ses bûches, son fabricateur et 2 cœurs ; B n'a ni fabricateur ni processeur, mais de
/// la RAM et un disque.
fn workshop(fabricator: Tier) -> (Engine, Base, Base, DeviceId) {
    let mut engine = engine();
    let a_parts = vec![Some(Part::Processor(Processor::Standard)), None, Some(Part::Ram(RamStick::Gb2)), None, None, None];
    let a = base(&mut engine, 0, vec![(ServerKind::Storage, disk(&[(LOG, 64)]))], Some(a_parts));
    let fab = engine.place_device(Pos::new(a.x, 1, 0), DeviceKind::Fabricator(fabricator)).unwrap();
    engine.insert_program(fab, 0, Program::new(ProgramKind::Craft, [(LOG, 1)], [(PLANK, 4)]).unwrap()).unwrap();
    let b_parts = vec![None, None, Some(Part::Ram(RamStick::Gb2)), None, None, None];
    let b = base(&mut engine, 100, vec![(ServerKind::Storage, disk(&[]))], Some(b_parts));
    engine.tick(&mut Chests::default());
    let (ida, idb) = (id(&engine, &a), id(&engine, &b));
    let link = engine.link_networks(ida, idb).unwrap();
    let shares = Shares {
        items: vec![ItemShare { key: LOG, write: false, cap: None }],
        machines: BTreeSet::from([fab]),
        cores: 2,
    };
    engine.set_shares(link, ida, shares);
    engine.tick(&mut Chests::default());
    (engine, a, b, fab)
}

/// Bûches et planches partout : stocks des deux réseaux, commandes, et ce que les crafts ont
/// transformé (1 bûche → 4 planches).
fn check_conservation(engine: &Engine, a: &Base, b: &Base) {
    let crafted = |key| engine.crafted().get(&key).map_or(0i128, |c| c.produced as i128 - c.consumed as i128);
    let held = |key| engine.order_items().get(&key).copied().unwrap_or(0) as i128;
    let logs = own(engine, a, LOG) as i128 + own(engine, b, LOG) as i128 + held(LOG);
    let planks = own(engine, a, PLANK) as i128 + own(engine, b, PLANK) as i128 + held(PLANK);
    assert_eq!(logs, 64 + crafted(LOG));
    assert_eq!(planks, crafted(PLANK));
}

#[test]
fn a_friend_orders_with_lent_items_machines_and_cores() {
    let (mut engine, a, b, _) = workshop(Tier::Three);
    let plan = engine.request_plan(b.pc, PLANK, 32).unwrap();
    engine.launch(plan).expect("les bûches de A, son fabricateur et ses cœurs suffisent");
    for _ in 0..30 {
        run(&mut engine, &mut Chests::default(), 20);
        check_conservation(&engine, &a, &b);
        if engine.orders().count() == 0 {
            break;
        }
    }
    assert_eq!(engine.orders().count(), 0);
    assert_eq!((own(&engine, &b, PLANK), own(&engine, &a, LOG)), (32, 56));
    let journal = &engine.link(engine.links().next().unwrap().0).unwrap().journal;
    let total = |event, key| journal.iter().filter(|e| e.event == event && e.key == key).map(|e| e.amount).sum::<u128>();
    assert_eq!((total(ShareEvent::Took, LOG), total(ShareEvent::Crafted, PLANK)), (8, 32));
}

#[test]
fn a_cut_link_lets_running_lots_finish_then_stops() {
    let (mut engine, a, b, fab) = workshop(Tier::One);
    let plan = engine.request_plan(b.pc, PLANK, 64).unwrap();
    engine.launch(plan).unwrap();
    run(&mut engine, &mut Chests::default(), 30);
    assert!(engine.fabricator_lot(fab).is_some(), "un lot de B tourne chez A");
    let link = engine.links().next().unwrap().0;
    assert!(engine.cut_link(link));
    // Le lot en cours finit sur le fabricateur de A, puis plus rien ne part.
    for _ in 0..40 {
        run(&mut engine, &mut Chests::default(), 20);
        check_conservation(&engine, &a, &b);
    }
    assert!(engine.fabricator_lot(fab).is_none());
    assert_eq!(engine.links().count(), 0, "le lien coupé disparaît quand ses lots ont fini");
    let (_, order) = engine.orders().next().expect("la commande de B attend");
    assert!(matches!(order.stall(), Some(Stall::NoFabricator | Stall::NoProcessor)), "{:?}", order.stall());
    assert!(own(&engine, &b, PLANK) + engine.order_items().get(&PLANK).copied().unwrap_or(0) > 0, "le lot fini est arrivé");
}

#[test]
fn links_survive_a_save_and_reload() {
    let (mut engine, _, b, _) = workshop(Tier::Two);
    engine.take_now(b.pc, LOG, 3);
    let state = engine.state();
    let mut reloaded = Engine::from_state(Balance::default(), state.clone()).unwrap();
    assert_eq!(reloaded.state(), state);
    reloaded.tick(&mut Chests::default());
    assert_eq!(reloaded.network_amount(b.pc, LOG), 61);
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n.max(1)
    }
}

/// Le compte des crafts d'un moteur : (bûches, planches) nettes.
fn net_crafted(engine: &Engine) -> [i128; 2] {
    let net = |key| engine.crafted().get(&key).map_or(0i128, |c| c.produced as i128 - c.consumed as i128);
    [net(LOG), net(PLANK)]
}

/// Des centaines d'actions au hasard entre deux réseaux reliés : prises et dépôts par l'ami,
/// commandes et annulations, liens coupés et refaits avec d'autres partages, serveur réseau
/// retiré puis remis, sauvegarde relue. Après chaque action, bûches et planches se comptent :
/// stocks des deux réseaux + commandes + mains du joueur de B = départ + crafts.
#[test]
fn nothing_is_created_or_lost_between_friends() {
    let mut seeds_with_crafts = 0;
    for seed in 1..=32u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let (mut engine, a, b, fab) = workshop(Tier::Two);
        // B a aussi un port de sortie (bûches et planches) et un port d'entrée sur un même
        // coffre : les ports passent par ce que A partage.
        {
            use nexus_engine::{CableKind, FilterRule, MatchMode, PortFilter, Side};
            engine.place_cable(Pos::new(103, 0, 0), CableKind::Copper(Tier::One)).unwrap();
            let export = engine.place_port(Pos::new(104, 0, 0), DeviceKind::ExportPort(Tier::Two), Side::Up).unwrap();
            let import = engine.place_port(Pos::new(105, 0, 0), DeviceKind::ImportPort(Tier::One), Side::Up).unwrap();
            engine.set_port_target(export, Some(CHEST));
            engine.set_port_target(import, Some(CHEST));
            let rules = [Some(FilterRule { key: LOG, mode: MatchMode::Exact }), Some(FilterRule { key: PLANK, mode: MatchMode::Exact })];
            engine.set_port(export, Side::Up, PortFilter::new(true, rules));
        }
        let mut chests = Chests::default();
        chests.limit.insert(CHEST, 40);
        let mut hands = [0u128; 2];
        // Le compte des crafts des moteurs d'avant chaque relecture.
        let mut before = [0i128; 2];
        let mut crafted_any = false;
        for step in 0..300 {
            let key = [LOG, PLANK][rng.below(2) as usize];
            let index = usize::from(key == PLANK);
            match rng.below(10) {
                0 | 1 => hands[index] += engine.take_now(b.pc, key, 1 + u128::from(rng.below(20))),
                2 => hands[index] -= engine.put_back(b.pc, key, hands[index]),
                3 => {
                    if let Some(plan) = engine.request_plan(b.pc, PLANK, 1 + u128::from(rng.below(24))) {
                        let _ = engine.launch(plan);
                        engine.forget_plan(plan);
                    }
                }
                4 => {
                    let live = engine.links().find(|(_, link)| !link.cut).map(|(id, _)| id);
                    if let Some(link) = live {
                        engine.cut_link(link);
                    } else if let Ok(link) = engine.link_networks(id(&engine, &a), id(&engine, &b)) {
                        let write = rng.below(2) == 0;
                        let cap = (rng.below(2) == 0).then(|| u128::from(rng.below(40)));
                        let shares = Shares {
                            items: vec![ItemShare { key: LOG, write, cap }, ItemShare { key: PLANK, write, cap }],
                            machines: BTreeSet::from([fab]),
                            cores: rng.below(4) as u32,
                        };
                        engine.set_shares(link, id(&engine, &a), shares);
                    }
                }
                5 => {
                    if engine.device(a.rack).unwrap().servers()[0].is_some() {
                        engine.take_server(a.rack, 0);
                    } else {
                        engine.insert_server(a.rack, 0, ServerKind::Network, Vec::new()).unwrap();
                    }
                }
                6 => {
                    let orders: Vec<_> = engine.orders().map(|(id, _)| id).collect();
                    if !orders.is_empty() {
                        engine.cancel_order(orders[rng.below(orders.len() as u64) as usize]);
                    }
                }
                7 => {
                    let crafted = net_crafted(&engine);
                    before = [before[0] + crafted[0], before[1] + crafted[1]];
                    engine = Engine::from_state(Balance::default(), engine.state()).expect("sauvegarde cohérente");
                    // La couche de jeu redonne leurs cibles aux ports.
                    for x in [104, 105] {
                        if let Some(port) = engine.device_at(Pos::new(x, 0, 0)) {
                            engine.set_port_target(port, Some(CHEST));
                        }
                    }
                }
                _ => {}
            }
            run(&mut engine, &mut chests, 1 + rng.below(30) as u32);
            let crafted = net_crafted(&engine);
            crafted_any |= crafted[1] > 0 || before[1] > 0;
            let held = |key| engine.order_items().get(&key).copied().unwrap_or(0) as i128;
            let chest = |key| chests.amount(CHEST, key) as i128;
            let logs = own(&engine, &a, LOG) as i128 + own(&engine, &b, LOG) as i128 + held(LOG) + hands[0] as i128 + chest(LOG);
            let planks = own(&engine, &a, PLANK) as i128 + own(&engine, &b, PLANK) as i128 + held(PLANK) + hands[1] as i128 + chest(PLANK);
            assert_eq!(logs, 64 + before[0] + crafted[0], "graine {seed}, étape {step} : bûches");
            assert_eq!(planks, before[1] + crafted[1], "graine {seed}, étape {step} : planches");
        }
        seeds_with_crafts += usize::from(crafted_any);
    }
    assert!(seeds_with_crafts >= 24, "B fait fabriquer chez A dans la plupart des graines ({seeds_with_crafts} sur 32)");
}

#[test]
fn a_friend_port_exports_and_imports_through_shared_items() {
    use nexus_engine::{CableKind, ExternalId, FilterRule, MatchMode, PortFilter, Side};
    let mut engine = engine();
    let a = base(&mut engine, 0, vec![(ServerKind::Storage, disk(&[(STONE, 100)]))], None);
    // B n'a pas de stockage : un port de sortie et un port d'entrée sur le PC, par du cuivre.
    let b = base(&mut engine, 100, Vec::new(), None);
    engine.place_cable(Pos::new(103, 0, 0), CableKind::Copper(Tier::One)).unwrap();
    let export = engine.place_port(Pos::new(104, 0, 0), DeviceKind::ExportPort(Tier::Three), Side::Up).unwrap();
    let import = engine.place_port(Pos::new(105, 0, 0), DeviceKind::ImportPort(Tier::Three), Side::Up).unwrap();
    const OUT: ExternalId = ExternalId(7);
    const IN: ExternalId = ExternalId(8);
    engine.set_port_target(export, Some(OUT));
    engine.set_port_target(import, Some(IN));
    engine.set_port(export, Side::Up, PortFilter::new(true, [Some(FilterRule { key: STONE, mode: MatchMode::Exact })]));
    engine.tick(&mut Chests::default());
    let link = engine.link_networks(id(&engine, &a), id(&engine, &b)).unwrap();
    let shares = Shares {
        items: vec![ItemShare { key: STONE, write: false, cap: None }, ItemShare { key: DIRT, write: true, cap: Some(30) }],
        ..Shares::default()
    };
    engine.set_shares(link, id(&engine, &a), shares);
    let mut chests = Chests::with(IN, DIRT, 50);
    run(&mut engine, &mut chests, 200);
    // Le port de sortie de B a vidé la pierre que A partage ; le port d'entrée a rangé chez A la
    // terre que B ne peut pas garder, jusqu'au plafond.
    assert_eq!((own(&engine, &a, STONE), chests.amount(OUT, STONE)), (0, 100));
    assert_eq!((own(&engine, &a, DIRT), chests.amount(IN, DIRT)), (30, 20));
    let journal = &engine.link(link).unwrap().journal;
    let total = |event, key| journal.iter().filter(|e| e.event == event && e.key == key).map(|e| e.amount).sum::<u128>();
    assert_eq!((total(ShareEvent::Took, STONE), total(ShareEvent::Stored, DIRT)), (100, 30));
    // Le partage coupé, plus rien ne passe.
    engine.cut_link(link);
    chests.items.insert((IN, DIRT), 20);
    run(&mut engine, &mut chests, 100);
    assert_eq!(own(&engine, &a, DIRT), 30);
    let _ = b;
}
