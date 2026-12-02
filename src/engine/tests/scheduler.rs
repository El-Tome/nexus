//! Le planificateur (spec 9.2) : des règles « quand … alors … » évaluées une fois par seconde.

mod common;

use common::*;
use nexus_engine::{
    Balance, DeviceId, DeviceKind, Engine, Medium, MediumFamily, Part, Processor, Program, ProgramKind, RamStick,
    ResourceKey, Rule, RuleAction, ServerKind, Tier, Trigger,
};

const LOG: ResourceKey = ResourceKey(10);
const PLANK: ResourceKey = ResourceKey(11);

/// Une baie (calcul, disque), un onduleur créatif, un fabricateur niveau 3 (bûche → 4 planches),
/// un PC et un planificateur, collés en ligne.
struct Base {
    engine: Engine,
    pc: DeviceId,
    scheduler: DeviceId,
}

fn base(logs: u128, planks: u128) -> Base {
    let mut engine = Engine::new(Balance::default());
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    engine.place_device(at(1), DeviceKind::CreativeUps).unwrap();
    let fabricator = engine.place_device(at(2), DeviceKind::Fabricator(Tier::Three)).unwrap();
    let pc = engine.place_device(at(3), DeviceKind::Pc).unwrap();
    let scheduler = engine.place_device(at(4), DeviceKind::Scheduler).unwrap();
    let parts = vec![Some(Part::Processor(Processor::Pro)), None, Some(Part::Ram(RamStick::Gb8)), None, None, None];
    engine.insert_compute_server(rack, 0, parts).unwrap();
    let disk = Medium::with_contents(MediumFamily::HardDrive, Tier::One, [(LOG, logs), (PLANK, planks)].into_iter().filter(|(_, n)| *n > 0));
    engine.insert_server(rack, 1, ServerKind::Storage, vec![Some(disk)]).unwrap();
    let program = Program::new(ProgramKind::Craft, [(LOG, 1)], [(PLANK, 4)]).unwrap();
    engine.insert_program(fabricator, 0, program).unwrap();
    engine.tick(&mut Chests::default());
    Base { engine, pc, scheduler }
}

fn seconds(base: &mut Base, seconds: u32) {
    run(&mut base.engine, &mut Chests::default(), seconds * 20);
}

fn amount(base: &mut Base, key: ResourceKey) -> u128 {
    base.engine.network_stock(base.pc).get(&key).copied().unwrap_or(0)
}

#[test]
fn a_low_stock_rule_orders_once_then_rearms_above_its_margin() {
    let mut base = base(100, 10);
    let rule = Rule { trigger: Trigger::Below(50), key: Some(PLANK), action: RuleAction::Craft(64) };
    assert!(base.engine.set_rule(base.scheduler, 0, rule));
    // Évaluée à la première seconde (le plan se calcule), lancée à la deuxième.
    seconds(&mut base, 2);
    // 10 < 50 : une commande de 64 planches, une seule.
    let orders: Vec<_> = base.engine.orders().map(|(_, order)| order.target()).collect();
    assert_eq!(orders, [(PLANK, 64)]);
    seconds(&mut base, 10);
    // Livrée : 74 planches, au-dessus de 50 + 5, la règle est réarmée sans rien commander.
    assert_eq!(base.engine.orders().count(), 0);
    assert_eq!(amount(&mut base, PLANK), 74);
    // On en prend 30 : 44 < 50, une nouvelle commande.
    assert_eq!(base.engine.take_now(base.pc, PLANK, 30), 30);
    seconds(&mut base, 2);
    assert_eq!(base.engine.orders().count(), 1);
}

#[test]
fn a_signal_rule_holds_between_its_thresholds() {
    let mut base = base(0, 40);
    let rule = Rule { trigger: Trigger::Below(50), key: Some(PLANK), action: RuleAction::Signal };
    base.engine.set_rule(base.scheduler, 0, rule);
    seconds(&mut base, 2);
    assert!(base.engine.scheduler(base.scheduler).unwrap().output());
    // 52 : au-dessus du seuil mais dans l'écart (50 + 5) : le signal tient.
    assert_eq!(base.engine.put_back(base.pc, PLANK, 12), 12);
    seconds(&mut base, 2);
    assert!(base.engine.scheduler(base.scheduler).unwrap().output());
    // 56 : réarmée, le signal tombe.
    base.engine.put_back(base.pc, PLANK, 4);
    seconds(&mut base, 2);
    assert!(!base.engine.scheduler(base.scheduler).unwrap().output());
}

#[test]
fn an_interval_pulses_and_redstone_fires_on_its_rising_edge() {
    let mut base = base(20, 0);
    base.engine.set_rule(base.scheduler, 0, Rule { trigger: Trigger::Every(5), key: None, action: RuleAction::Signal });
    let mut pulses = 0;
    for _ in 0..20 {
        seconds(&mut base, 1);
        pulses += usize::from(base.engine.scheduler(base.scheduler).unwrap().output());
    }
    assert_eq!(pulses, 4, "une seconde de signal toutes les 5 secondes");

    base.engine.set_rule(base.scheduler, 0, Rule { trigger: Trigger::Redstone, key: Some(PLANK), action: RuleAction::Craft(4) });
    base.engine.set_scheduler_input(base.scheduler, true);
    seconds(&mut base, 5);
    assert_eq!(amount(&mut base, PLANK), 4, "une commande au front montant, pas à chaque seconde");
    base.engine.set_scheduler_input(base.scheduler, false);
    seconds(&mut base, 2);
    base.engine.set_scheduler_input(base.scheduler, true);
    seconds(&mut base, 5);
    assert_eq!(amount(&mut base, PLANK), 8);
}

#[test]
fn rules_survive_a_save_and_reload() {
    let mut base = base(5, 0);
    let rule = Rule { trigger: Trigger::Above(3), key: Some(LOG), action: RuleAction::Signal };
    base.engine.set_rule(base.scheduler, 7, rule);
    let state = base.engine.state();
    let reloaded = Engine::from_state(Balance::default(), state.clone()).unwrap();
    assert_eq!(reloaded.scheduler(base.scheduler).unwrap().rules()[7], rule);
    assert_eq!(reloaded.state(), state);
}

#[test]
fn an_energy_rule_signals_when_the_reserve_runs_low() {
    let mut engine = Engine::new(Balance::default());
    let ups = engine.place_device(at(0), DeviceKind::Ups(Tier::One)).unwrap();
    engine.place_device(at(1), DeviceKind::Pc).unwrap();
    let scheduler = engine.place_device(at(2), DeviceKind::Scheduler).unwrap();
    engine.tick(&mut Chests::default());
    engine.receive_energy(ups, 30_000);
    engine.set_rule(scheduler, 0, Rule { trigger: Trigger::EnergyBelow(20_000), key: None, action: RuleAction::Signal });
    run(&mut engine, &mut Chests::default(), 40);
    assert!(!engine.scheduler(scheduler).unwrap().output(), "30 000 FE : au-dessus du seuil");
    engine.set_rule(scheduler, 0, Rule { trigger: Trigger::EnergyBelow(40_000), key: None, action: RuleAction::Signal });
    run(&mut engine, &mut Chests::default(), 40);
    assert!(engine.scheduler(scheduler).unwrap().output(), "sous 40 000 FE : le signal part");
}

/// Un port d'entrée qui chauffe la baie (un disque dur très chaud), contre un planificateur :
/// « chaleur au-dessus de 60 °C → couper les ports ». La baie se régule sans jamais se mettre
/// en pause.
#[test]
fn a_heat_rule_cuts_the_ports_that_heat_the_rack() {
    let mut balance = Balance::default();
    balance.heat_media[MediumFamily::HardDrive.index()] = 1_000;
    let mut engine = Engine::new(balance);
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    engine.insert_server(rack, 0, ServerKind::Storage, vec![Some(Medium::new(MediumFamily::HardDrive, Tier::Three))]).unwrap();
    engine.place_device(at(1), DeviceKind::CreativeUps).unwrap();
    let scheduler = engine.place_device(at(2), DeviceKind::Scheduler).unwrap();
    let port = engine.place_port(at(3), DeviceKind::ImportPort(Tier::Three), nexus_engine::Side::Up).unwrap();
    engine.set_port_target(port, Some(CHEST));
    engine.set_rule(scheduler, 0, Rule { trigger: Trigger::HeatAbove(60), key: None, action: RuleAction::PortsOff });
    let mut chests = Chests::with(CHEST, STONE, 1_000_000);
    let mut cut = false;
    let mut hottest = 0;
    for _ in 0..60 {
        run(&mut engine, &mut chests, 20);
        cut |= engine.device(port).unwrap().port().unwrap().paused();
        hottest = hottest.max(engine.rack_heat(rack).unwrap().temperature);
        assert!(!engine.device(rack).unwrap().overheated(), "la baie ne se met jamais en pause");
        assert_eq!(stored(&engine) + chests.total(), 1_000_000);
    }
    assert!(cut, "le port a été coupé");
    assert!(hottest >= 600 && hottest < 900, "{hottest}");
    // Sans règle de port, le planificateur rend la main.
    engine.set_rule(scheduler, 0, Rule::default());
    run(&mut engine, &mut chests, 40);
    assert!(!engine.device(port).unwrap().port().unwrap().paused());
}

#[test]
fn a_redstone_rule_runs_the_ports_only_while_powered() {
    let mut engine = Engine::new(Balance::default());
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    engine.insert_server(rack, 0, ServerKind::Storage, vec![Some(Medium::new(MediumFamily::HardDrive, Tier::One))]).unwrap();
    engine.place_device(at(1), DeviceKind::CreativeUps).unwrap();
    let scheduler = engine.place_device(at(2), DeviceKind::Scheduler).unwrap();
    let port = engine.place_port(at(3), DeviceKind::ImportPort(Tier::One), nexus_engine::Side::Up).unwrap();
    engine.set_port_target(port, Some(CHEST));
    engine.set_rule(scheduler, 0, Rule { trigger: Trigger::Redstone, key: None, action: RuleAction::PortsOn });
    let mut chests = Chests::with(CHEST, STONE, 10_000);
    // Les règles s'évaluent une fois par seconde : après la première, le port est coupé.
    run(&mut engine, &mut chests, 21);
    let before = stored(&engine);
    run(&mut engine, &mut chests, 100);
    assert_eq!(stored(&engine), before, "sans signal, le port ne tourne pas");
    engine.set_scheduler_input(scheduler, true);
    run(&mut engine, &mut chests, 100);
    assert!(stored(&engine) > before);
    engine.set_scheduler_input(scheduler, false);
    run(&mut engine, &mut chests, 40);
    let after = stored(&engine);
    run(&mut engine, &mut chests, 100);
    assert_eq!(stored(&engine), after, "signal coupé : le port s'arrête");
}
