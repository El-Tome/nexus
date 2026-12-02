//! Porte du jalon 0 : 1 M types et 10 000 machines sous 2 ms par tick serveur
//! (`docs/conception.md`).
//!
//! `cargo bench -p nexus-engine --bench tick`. Sans dépendance : chronomètre, médiane et max sur
//! plusieurs ticks, en mode [`Compute::threads`] comme en jeu. Le réseau : 100 rangées de câble
//! cuivre 3, un lecteur de bureau tous les deux blocs, une colonne qui relie les rangées ; 1 M
//! types répartis sur des SSD de 128 types, dans de grandes baies le long de la colonne (le
//! lecteur de bureau ne prend que disquettes et CD). Toutes les machines passent par la
//! colonne : c'est le pire cas pour le partage de la bande passante.

use std::hint::black_box;
use std::time::{Duration, Instant};

use nexus_engine::{
    Balance, CableKind, Compute, DeviceId, DeviceKind, Engine, ExternalId, Externals, Medium,
    MediumFamily, Pos, ResourceKey, ServerKind, Tier,
};

const MACHINES: usize = 10_000;
const PER_ROW: usize = 100;
const TYPES: u32 = 1_000_000;
const BUDGET: Duration = Duration::from_millis(2);

/// Un inventaire sans fond : il a toujours l'objet et toujours la place.
struct Bottomless;

impl Externals for Bottomless {
    fn available(&mut self, _: ExternalId, _: ResourceKey, max: u128) -> u128 {
        max
    }
    fn space(&mut self, _: ExternalId, _: ResourceKey, max: u128) -> u128 {
        max
    }
    fn take(&mut self, _: ExternalId, _: ResourceKey, amount: u128) -> u128 {
        amount
    }
    fn put(&mut self, _: ExternalId, _: ResourceKey, amount: u128) -> u128 {
        amount
    }
}

fn row_z(row: usize) -> i32 {
    (row * 2) as i32
}

fn build() -> (Engine, Vec<DeviceId>) {
    let mut engine = Engine::new(Balance::default());
    let copper = CableKind::Copper(Tier::Three);
    let rows = MACHINES / PER_ROW;
    for row in 0..rows {
        for x in 0..(PER_ROW * 2) as i32 {
            engine.place_cable(Pos::new(x, 0, row_z(row)), copper).unwrap();
        }
    }
    for z in 0..row_z(rows - 1) {
        engine.place_cable(Pos::new(-1, 0, z), copper).unwrap();
    }
    let mut drives = Vec::with_capacity(MACHINES);
    for row in 0..rows {
        for i in 0..PER_ROW {
            let pos = Pos::new((i * 2) as i32, 1, row_z(row));
            drives.push(engine.place_device(pos, DeviceKind::DesktopDrive).unwrap());
        }
    }
    let per_medium = engine.balance().medium(MediumFamily::Ssd, Tier::One).max_types as u32;
    let mut next = 0;
    let mut z = 0;
    while next < TYPES {
        let rack = engine.place_device(Pos::new(-2, 0, z), DeviceKind::LargeRack).unwrap();
        z += 1;
        for server in 0..8 {
            let media = (0..ServerKind::AdvancedStorage.media())
                .map(|_| {
                    (next < TYPES).then(|| {
                        let end = (next + per_medium).min(TYPES);
                        let contents = (next..end).map(|key| (ResourceKey(key), 64));
                        next = end;
                        Medium::with_contents(MediumFamily::Ssd, Tier::One, contents)
                    })
                })
                .collect();
            engine.insert_server(rack, server, ServerKind::AdvancedStorage, media).unwrap();
        }
    }
    (engine, drives)
}

/// Un transfert par machine, des `count` premières : la moitié fait entrer, l'autre sortir, un
/// type déjà stocké, sans jamais finir. Les départs s'étalent sur `spread` ticks (1 = toutes au
/// même tick, le pire cas : elles déplacent ensuite leurs objets au même rythme, aux mêmes ticks).
fn start(engine: &mut Engine, drives: &[DeviceId], count: usize, spread: usize) -> Duration {
    let mut longest = Duration::ZERO;
    for round in 0..spread {
        for (index, &drive) in drives.iter().take(count).enumerate().filter(|(i, _)| i % spread == round) {
            let key = ResourceKey((index as u32 * 7_919) % TYPES);
            let chest = ExternalId(index as u32);
            if index % 2 == 0 {
                engine.import(drive, chest, key, 1_000_000_000).unwrap();
            } else {
                engine.export(drive, chest, key, 1_000_000_000).unwrap();
            }
        }
        if spread > 1 {
            longest = longest.max(tick(engine, drives));
        }
    }
    longest
}

fn stop_all(engine: &mut Engine) {
    let ids: Vec<_> = engine.transfers().map(|(id, _)| id).collect();
    for id in ids {
        engine.cancel(id);
    }
}

/// Un tick chronométré ; l'énergie est remise avant, hors chrono.
fn tick(engine: &mut Engine, drives: &[DeviceId]) -> Duration {
    for &drive in drives {
        engine.receive_energy(drive, 1_000);
    }
    let start = Instant::now();
    black_box(engine.tick(&mut Bottomless));
    start.elapsed()
}

/// Des ticks jusqu'à ce que les workers aient fini et que leurs résultats soient appliqués.
/// Renvoie le tick le plus long pendant ce temps (lancement et application compris).
fn settle(engine: &mut Engine, drives: &[DeviceId]) -> Duration {
    let mut longest = tick(engine, drives);
    while engine.workers_busy() {
        std::thread::sleep(Duration::from_millis(1));
        longest = longest.max(tick(engine, drives));
    }
    longest.max(tick(engine, drives))
}

fn steady(engine: &mut Engine, drives: &[DeviceId], ticks: usize) -> (Duration, Duration) {
    let mut times: Vec<Duration> = (0..ticks).map(|_| tick(engine, drives)).collect();
    times.sort_unstable();
    (times[times.len() / 2], *times.last().unwrap())
}

fn verdict(time: Duration) -> &'static str {
    // La porte se juge sur le pire tick, pas seulement la médiane.
    if time <= BUDGET { "ok" } else { "AU-DELÀ" }
}

fn report(label: &str, (median, max): (Duration, Duration)) {
    println!("{label:<40} médiane {median:>10.3?}   max {max:>10.3?}   {}", verdict(max));
}

fn report_change(label: &str, longest: Duration, engine: &Engine) {
    let times = engine.worker_times();
    println!(
        "{label:<40} tick max {longest:>9.3?} {:<8} worker : topologie {:.2?}, partage {:.2?}",
        verdict(longest),
        times.topology,
        times.flow
    );
}

fn main() {
    let ticks: usize = std::env::var("NEXUS_BENCH_TICKS").ok().and_then(|v| v.parse().ok()).unwrap_or(40);
    let clock = Instant::now();
    let (mut engine, drives) = build();
    engine.set_compute(Compute::threads());
    println!(
        "Réseau : {} machines, {} câbles, {} types — construit en {:.2?}",
        drives.len(),
        engine.cables().count(),
        TYPES,
        clock.elapsed()
    );
    println!("Budget : {BUDGET:?} par tick (thread de tick, médiane et max) ; les workers tournent à côté.\n");

    report_change("Mise en place", settle(&mut engine, &drives), &engine);
    report("Au repos (aucun transfert)", steady(&mut engine, &drives, ticks));

    for (active, spread) in [(100, 1), (1_000, 1), (MACHINES, 1), (MACHINES, 20)] {
        stop_all(&mut engine);
        let when = if spread == 1 { "au même tick" } else { "en 1 s" };
        let longest = start(&mut engine, &drives, active, spread).max(settle(&mut engine, &drives));
        report_change(&format!("{active} machines démarrent {when}"), longest, &engine);
        report(&format!("{active} machines au travail"), steady(&mut engine, &drives, ticks));
    }

    // Casser puis reposer un câble au bout d'une rangée : topologie et partage recalculés.
    let far = Pos::new((PER_ROW * 2 - 1) as i32, 0, row_z(MACHINES / PER_ROW - 1));
    let kind = engine.remove_cable(far).unwrap();
    report_change("Un câble cassé", settle(&mut engine, &drives), &engine);
    engine.place_cable(far, kind).unwrap();
    report_change("Le câble reposé", settle(&mut engine, &drives), &engine);
    report("10000 machines au travail, ensuite", steady(&mut engine, &drives, ticks));

    let clock = Instant::now();
    let stock = black_box(engine.network_stock(drives[0]));
    println!("\n/nexus stock sur 1 M types : {:.2?} ({} types)", clock.elapsed(), stock.len());
    drop(engine);
    autocraft(ticks);
}

/// Porte du jalon 2 côté performances : 500 commandes de 64 planches à la fois, sur 1 000
/// fabricateurs niveau 3 collés en bloc et 2 048 cœurs (4 serveurs de calcul à 2 processeurs
/// « fin de partie »). Les plans se calculent sur des workers ; on mesure le tick qui envoie
/// les lots, puis les ticks en régime. Chaleur coupée : sans échangeur, ces processeurs
/// mettraient la baie en pause, et on mesure le moteur, pas l'équilibrage.
fn autocraft(ticks: usize) {
    use nexus_engine::{Part, Processor, Program, ProgramKind, RamStick};
    const FABRICATORS: i32 = 10;
    const ORDERS: usize = 500;
    let log = ResourceKey(1);
    let plank = ResourceKey(2);
    let mut balance = Balance::default();
    balance.heat_enabled = 0;
    let mut engine = Engine::new(balance);
    let rack = engine.place_device(Pos::new(-1, 0, 0), DeviceKind::LargeRack).unwrap();
    engine.place_device(Pos::new(-2, 0, 0), DeviceKind::CreativeUps).unwrap();
    let pc = engine.place_device(Pos::new(-1, 1, 0), DeviceKind::Pc).unwrap();
    for server in 0..4 {
        let mut parts = vec![Some(Part::Processor(Processor::Endgame)), Some(Part::Processor(Processor::Endgame))];
        parts.extend([Some(Part::Ram(RamStick::Gb32)); 4]);
        engine.insert_compute_server(rack, server, parts).unwrap();
        let ssd = Medium::with_contents(MediumFamily::Ssd, Tier::Three, [(log, 10_000_000)]);
        engine.insert_server(rack, 4 + server, ServerKind::Storage, vec![Some(ssd)]).unwrap();
    }
    let program = Program::new(ProgramKind::Craft, [(log, 1)], [(plank, 4)]).unwrap();
    let mut first = None;
    for x in 0..FABRICATORS {
        for y in 0..FABRICATORS {
            for z in 0..FABRICATORS {
                let id = engine.place_device(Pos::new(x, y, z), DeviceKind::Fabricator(Tier::Three)).unwrap();
                first.get_or_insert(id);
            }
        }
    }
    engine.insert_program(first.unwrap(), 0, program).unwrap();
    engine.set_compute(Compute::threads());
    for _ in 0..3 {
        engine.tick(&mut Bottomless);
        engine.wait_for_workers();
    }
    let plans: Vec<_> = (0..ORDERS).filter_map(|_| engine.request_plan(pc, plank, 64)).collect();
    engine.wait_for_plans();
    let clock = Instant::now();
    let launched = plans.iter().filter(|&&plan| engine.launch(plan).is_ok()).count();
    let launch = clock.elapsed();
    println!("\nAutocraft : {launched} commandes de 64 planches, 1000 fabricateurs niveau 3, 2048 cœurs");
    println!("{:<40} {launch:>10.3?} pour toutes (réservation du stock)", "Lancement");
    let mut times = Vec::new();
    let mut rounds = 0;
    while engine.orders().count() > 0 && rounds < 20 * 120 {
        let clock = Instant::now();
        black_box(engine.tick(&mut Bottomless));
        times.push(clock.elapsed());
        rounds += 1;
    }
    let first_tick = times.first().copied().unwrap_or_default();
    report_change("Premier tick (les lots partent)", first_tick, &engine);
    times.sort_unstable();
    let median = times[times.len() / 2];
    let max = *times.last().unwrap();
    report(&format!("{rounds} ticks jusqu'à la dernière livraison"), (median, max));
    let _ = ticks;
}
