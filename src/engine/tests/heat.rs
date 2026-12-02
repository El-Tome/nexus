//! La chaleur des baies (spec 3) : elle ralentit puis met en pause, sans rien perdre, et
//! l'échangeur la fait redescendre.

mod common;

use common::*;
use nexus_engine::{
    Balance, Cooler, DeviceId, DeviceKind, Engine, Medium, MediumFamily, Part, Processor, Program, ProgramKind, RamStick,
    ResourceKey, ServerKind, Side, Stall, Tier, PAUSE_AT, RESUME_BELOW, ROOM_TEMPERATURE,
};

/// Une baie avec un disque dur, un onduleur créatif et un port d'entrée niveau 3 qui vide un
/// coffre de pierre dans la baie. `hdd_heat` : la chaleur d'un disque dur actif (dixièmes de °C).
struct Room {
    engine: Engine,
    chests: Chests,
    rack: DeviceId,
}

const START: u128 = 1_000_000;

fn room(hdd_heat: u64) -> Room {
    let mut balance = Balance::default();
    balance.heat_media[MediumFamily::HardDrive.index()] = hdd_heat;
    let mut engine = Engine::new(balance);
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    engine.insert_server(rack, 0, ServerKind::Storage, vec![Some(Medium::new(MediumFamily::HardDrive, Tier::Three))]).unwrap();
    engine.place_device(at(1), DeviceKind::CreativeUps).unwrap();
    let port = engine.place_port(at(2), DeviceKind::ImportPort(Tier::Three), Side::Up).unwrap();
    engine.set_port_target(port, Some(CHEST));
    Room { engine, chests: Chests::with(CHEST, STONE, START), rack }
}

impl Room {
    fn seconds(&mut self, seconds: u32) {
        run(&mut self.engine, &mut self.chests, seconds * 20);
        assert_eq!(stored(&self.engine) + self.chests.total(), START, "rien ne se crée ni ne se perd");
    }

    fn temperature(&self) -> u64 {
        self.engine.rack_heat(self.rack).unwrap().temperature
    }

    /// Un échangeur collé à la baie (au-dessus), avec ces modules.
    fn exchanger(&mut self, coolers: &[Cooler]) -> DeviceId {
        let exchanger = self.engine.place_device(nexus_engine::Pos::new(0, 1, 0), DeviceKind::Exchanger).unwrap();
        for (index, &cooler) in coolers.iter().enumerate() {
            assert!(self.engine.set_cooler(exchanger, index, Some(cooler)));
        }
        exchanger
    }
}

#[test]
fn a_quiet_rack_stays_at_room_temperature() {
    // Valeurs par défaut : un disque dur actif chauffe de 1 °C, l'air libre en dissipe 20.
    let mut room = room(10);
    room.seconds(20);
    assert_eq!(room.temperature(), ROOM_TEMPERATURE);
    let heat = room.engine.rack_heat(room.rack).unwrap();
    assert_eq!((heat.produced, heat.dissipated, heat.speed), (10, 200, 100), "un disque dur actif, l'air libre");
}

#[test]
fn an_overheated_rack_pauses_then_resumes_below_80() {
    // Un disque dur actif à 100 °C de chaleur : la baie vise 120 °C.
    let mut room = room(1_000);
    let mut hottest = 0;
    let mut paused = false;
    let mut resumed = false;
    let mut was_paused = false;
    for _ in 0..40 {
        room.seconds(1);
        let heat = room.engine.rack_heat(room.rack).unwrap();
        hottest = hottest.max(heat.temperature);
        let device = room.engine.device(room.rack).unwrap();
        assert_eq!(device.overheated(), heat.paused);
        assert_eq!(device.powered(), !heat.paused, "en pause, la baie compte comme sans énergie");
        if heat.paused {
            assert!(heat.temperature >= RESUME_BELOW);
        } else if was_paused {
            resumed = true;
            assert!(heat.temperature < RESUME_BELOW, "reprise sous 80 °C");
        }
        paused |= heat.paused;
        was_paused = heat.paused;
    }
    assert!(hottest >= PAUSE_AT, "elle atteint 90 °C ({hottest})");
    assert!(paused && resumed, "en pause, puis reprise sous 80 °C");
    assert!(hottest < 1_000, "en pause, elle ne chauffe plus : jamais 100 °C ({hottest})");
}

#[test]
fn a_warm_rack_slows_its_media() {
    // 60 °C de chaleur : la baie vise 60 °C... plus l'air libre : 20 + 60 − 20. On monte à
    // 80 °C de chaleur pour viser 80 °C : vitesse 75 %.
    let mut warm = room(800);
    let mut cool = room(0);
    warm.seconds(20);
    cool.seconds(20);
    let heat = warm.engine.rack_heat(warm.rack).unwrap();
    assert!(!heat.paused);
    assert!((780..=800).contains(&heat.temperature), "{}", heat.temperature);
    assert!((74..=76).contains(&heat.speed), "{}", heat.speed);
    let (before_warm, before_cool) = (stored(&warm.engine), stored(&cool.engine));
    warm.seconds(10);
    cool.seconds(10);
    let (moved_warm, moved_cool) = (stored(&warm.engine) - before_warm, stored(&cool.engine) - before_cool);
    assert!(moved_warm * 100 <= moved_cool * 80 && moved_warm * 100 >= moved_cool * 70, "{moved_warm} contre {moved_cool}");
}

#[test]
fn an_exchanger_cools_its_rack_and_draws_power_for_its_modules() {
    let mut room = room(1_000);
    room.seconds(8);
    assert!(room.temperature() > 700);
    // Watercooling (150) sans pompe : sans effet ; avec la pompe et un ventilateur : 170 de plus.
    let exchanger = room.exchanger(&[Cooler::Watercooling]);
    room.seconds(2);
    assert_eq!(room.engine.rack_heat(room.rack).unwrap().dissipated, 200);
    room.engine.set_cooler(exchanger, 1, Some(Cooler::Pump));
    room.engine.set_cooler(exchanger, 2, Some(Cooler::Fan));
    room.seconds(30);
    let heat = room.engine.rack_heat(room.rack).unwrap();
    assert_eq!(heat.dissipated, 200 + 1_500 + 200);
    assert_eq!(heat.temperature, ROOM_TEMPERATURE);
    assert!(!heat.paused && heat.speed == 100);
    assert_eq!(room.engine.exchanger_rack(exchanger), Some(room.rack));

    // Seul sur un onduleur : watercooling 4 FE, pompe 1, ventilateur 1.
    let mut engine = engine();
    let ups = engine.place_device(at(0), DeviceKind::Ups(Tier::One)).unwrap();
    let exchanger = engine.place_device(at(1), DeviceKind::Exchanger).unwrap();
    for (index, cooler) in [Cooler::Watercooling, Cooler::Pump, Cooler::Fan].into_iter().enumerate() {
        engine.set_cooler(exchanger, index, Some(cooler));
    }
    engine.tick(&mut Chests::default());
    engine.receive_energy(ups, 10_000);
    run(&mut engine, &mut Chests::default(), 100);
    assert_eq!(engine.network_energy(ups), 10_000 - 600);
    engine.set_cooler(exchanger, 0, None);
    run(&mut engine, &mut Chests::default(), 100);
    assert_eq!(engine.network_energy(ups), 10_000 - 600 - 200);
}

#[test]
fn heat_can_be_switched_off_and_coolers_survive_a_reload() {
    let mut room = room(1_000);
    let exchanger = room.exchanger(&[Cooler::Fan, Cooler::Radiator]);
    let mut balance = room.engine.balance().clone();
    balance.heat_enabled = 0;
    room.engine.set_balance(balance.clone());
    room.seconds(20);
    assert_eq!(room.temperature(), ROOM_TEMPERATURE);
    let state = room.engine.state();
    let reloaded = Engine::from_state(balance, state.clone()).unwrap();
    assert_eq!(reloaded.state(), state);
    assert_eq!(reloaded.device(exchanger).unwrap().coolers(), [Some(Cooler::Fan), Some(Cooler::Radiator), None, None]);
}

const LOG: ResourceKey = ResourceKey(10);
const PLANK: ResourceKey = ResourceKey(11);

#[test]
fn hot_processors_pause_their_orders_without_losing_anything() {
    // Un processeur basique (2 cœurs) qui chauffe de 200 °C à pleine charge, deux fabricateurs
    // niveau 1 : la commande chauffe la baie, se met en pause « baie en surchauffe », et finit.
    let mut balance = Balance::default();
    balance.processors[Processor::Basic.index()].heat = 2_000;
    balance.order_stall_seconds = 1;
    let mut engine = Engine::new(balance);
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    engine.place_device(at(1), DeviceKind::CreativeUps).unwrap();
    let parts = vec![Some(Part::Processor(Processor::Basic)), None, Some(Part::Ram(RamStick::Gb2)), None, None, None];
    engine.insert_compute_server(rack, 0, parts).unwrap();
    let disk = Medium::with_contents(MediumFamily::HardDrive, Tier::One, [(LOG, 64)]);
    engine.insert_server(rack, 1, ServerKind::Storage, vec![Some(disk)]).unwrap();
    let pc = engine.place_device(at(2), DeviceKind::Pc).unwrap();
    for x in 3..5 {
        let fabricator = engine.place_device(at(x), DeviceKind::Fabricator(Tier::One)).unwrap();
        engine.insert_program(fabricator, 0, Program::new(ProgramKind::Craft, [(LOG, 1)], [(PLANK, 4)]).unwrap()).unwrap();
    }
    engine.tick(&mut Chests::default());
    let plan = engine.request_plan(pc, PLANK, 256).unwrap();
    engine.launch(plan).unwrap();
    let mut overheated = false;
    for _ in 0..600 {
        run(&mut engine, &mut Chests::default(), 20);
        if let Some((_, order)) = engine.orders().next() {
            overheated |= order.stall() == Some(Stall::Overheated);
        }
        if engine.orders().next().is_none() {
            break;
        }
    }
    assert!(overheated, "la commande a attendu sa baie en surchauffe");
    assert_eq!(engine.orders().count(), 0, "et elle a fini");
    let stock = engine.network_stock(pc);
    assert_eq!((stock.get(&LOG).copied(), stock.get(&PLANK).copied()), (None, Some(256)));
}
