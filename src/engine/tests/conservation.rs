//! Aucun objet n'apparaît ni ne disparaît, quoi qu'on fasse au réseau (porte du jalon 0).
//!
//! Des milliers d'opérations tirées au hasard (câbles posés et coupés en plein transfert,
//! supports retirés, appareils cassés, énergie qui manque, ports posés et cassés) ; après chaque tick, la somme des
//! coffres, des supports en place et des supports retirés reste égale au départ. La réserve
//! d'énergie de chaque réseau reste aussi la somme des tampons de ses appareils.
//!
//! Le même scénario tourne avec les calculs sur des threads : la topologie et le partage
//! arrivent alors avec un ou plusieurs ticks de retard, et rien ne doit en souffrir.

mod common;

use common::*;
use nexus_engine::{
    CableKind, Compute, DeviceId, DeviceKind, Engine, ExternalId, FilterRule, MatchMode, Medium, MediumFamily,
    PortFilter, Pos, ResourceKey, Side, Tier,
};

/// Générateur pseudo-aléatoire minimal (xorshift64) : reproductible, sans dépendance.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }
}

const DRIVES: [i32; 3] = [0, 8, 16];
const KEYS: [ResourceKey; 4] = [ResourceKey(1), ResourceKey(2), ResourceKey(3), ResourceKey(4)];
const CHESTS: [ExternalId; 3] = [ExternalId(1), ExternalId(2), ExternalId(3)];

fn random_medium(rng: &mut Rng) -> Medium {
    let family = rng.pick(&[MediumFamily::Floppy, MediumFamily::Floppy, MediumFamily::Cd]);
    Medium::new(family, rng.pick(&Tier::ALL))
}

/// Chaque réseau : sa réserve est la somme des tampons de ses appareils encore en place.
fn check_energy(engine: &mut Engine, seed: u64) {
    let networks = engine.topology().networks().to_vec();
    for network in networks {
        let Some(&first) = network.devices.iter().find(|&&id| engine.device(id).is_some()) else { continue };
        let sum: u64 = network.devices.iter().filter_map(|&id| engine.device(id)).map(|d| d.energy()).sum();
        assert_eq!(engine.network_energy(first), sum, "graine {seed}, tick {}", engine.ticks());
    }
}

fn scenario(seed: u64, steps: u32, compute: Compute) {
    let mut rng = Rng(seed);
    let mut engine = Engine::new(nexus_engine::Balance::default());
    engine.set_compute(compute);
    let mut chests = Chests::default();
    for chest in CHESTS {
        for key in KEYS {
            chests.items.insert((chest, key), 300 + rng.below(700) as u128);
        }
    }
    chests.limit.insert(ExternalId(3), 2_500);
    let initial = chests.total();
    let mut removed: u128 = 0;
    let mut drives: Vec<(i32, Option<DeviceId>)> = DRIVES.iter().map(|&x| (x, None)).collect();
    for entry in &mut drives {
        entry.1 = Some(engine.place_device(at(entry.0), DeviceKind::DesktopDrive).unwrap());
    }
    // Deux places de port, au-dessus des câbles.
    let mut ports: Vec<(Pos, Option<DeviceId>)> = vec![(Pos::new(4, 1, 0), None), (Pos::new(12, 1, 0), None)];

    for _ in 0..steps {
        let placed: Vec<DeviceId> = drives.iter().filter_map(|d| d.1).collect();
        match rng.below(12) {
            0 | 1 => {
                let x = rng.pick(&[1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 13, 14, 15]);
                if engine.remove_cable(at(x)).is_none() {
                    let tier = rng.pick(&Tier::ALL);
                    let _ = engine.place_cable(at(x), CableKind::Copper(tier));
                }
            }
            2 if !placed.is_empty() => {
                let device = rng.pick(&placed);
                let _ = engine.insert_medium(device, rng.below(2) as usize, random_medium(&mut rng));
            }
            3 if !placed.is_empty() => {
                let device = rng.pick(&placed);
                if let Some(medium) = engine.take_medium(device, rng.below(2) as usize) {
                    removed += medium.used();
                }
            }
            4 | 5 | 6 if !placed.is_empty() => {
                let device = rng.pick(&placed);
                let amount = 1 + rng.below(400) as u128;
                let (chest, key) = (rng.pick(&CHESTS), rng.pick(&KEYS));
                if rng.below(2) == 0 {
                    engine.import(device, chest, key, amount);
                } else {
                    engine.export(device, chest, key, amount);
                }
            }
            7 => {
                let ids: Vec<_> = engine.transfers().map(|(id, _)| id).collect();
                if !ids.is_empty() {
                    engine.cancel(rng.pick(&ids));
                }
            }
            8 | 9 if !placed.is_empty() => {
                let device = rng.pick(&placed);
                engine.receive_energy(device, rng.below(60));
            }
            10 => {
                let slot = rng.below(drives.len() as u64) as usize;
                match drives[slot].1.take() {
                    Some(device) => {
                        let gone = engine.remove_device(device).unwrap();
                        removed += gone.media.iter().map(Medium::used).sum::<u128>();
                    }
                    None => {
                        drives[slot].1 = engine.place_device(at(drives[slot].0), DeviceKind::DesktopDrive).ok();
                    }
                }
            }
            11 => {
                let slot = rng.below(ports.len() as u64) as usize;
                match ports[slot].1.take() {
                    Some(port) => {
                        engine.remove_device(port).unwrap();
                    }
                    None => {
                        let tier = rng.pick(&Tier::ALL);
                        let kind = if rng.below(2) == 0 { DeviceKind::ImportPort(tier) } else { DeviceKind::ExportPort(tier) };
                        let port = engine.place_port(ports[slot].0, kind, Side::Up).unwrap();
                        engine.set_port_target(port, Some(rng.pick(&CHESTS)));
                        let rule = Some(FilterRule { key: rng.pick(&KEYS), mode: MatchMode::Exact });
                        let filter = match rng.below(3) {
                            0 => PortFilter::default(),
                            1 => PortFilter::new(true, [rule]),
                            _ => PortFilter::new(false, [rule]),
                        };
                        engine.set_port(port, Side::Up, filter);
                        ports[slot].1 = Some(port);
                    }
                }
            }
            _ => {}
        }
        engine.tick(&mut chests);
        assert_eq!(
            chests.total() + stored(&engine) + removed,
            initial,
            "graine {seed}, tick {}",
            engine.ticks()
        );
        check_energy(&mut engine, seed);
    }
    engine.wait_for_workers();
    assert!(stored(&engine) + removed > 0, "graine {seed} : le scénario n'a rien déplacé");
}

#[test]
fn nothing_is_created_or_lost_under_random_operations() {
    for seed in 1..=40u64 {
        scenario(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15), 2_000, Compute::Inline);
    }
}

#[test]
fn nothing_is_lost_when_workers_lag_behind() {
    let threads = Compute::Threads { topology: 0, flow: 0 };
    for seed in 41..=50u64 {
        scenario(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15), 2_000, threads);
    }
}
