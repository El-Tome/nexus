//! L'autocraft (spec 7 et 8) : le calcul du plan, puis les commandes dans le moteur. Rien n'est
//! créé ni perdu : seuls les crafts transforment des objets, et le moteur en tient le compte.

mod common;

use std::collections::{BTreeMap, HashMap};

use common::*;
use nexus_engine::{
    Balance, DeviceId, DeviceKind, Engine, LaunchError, Medium, MediumFamily, OrderId, OrderState, Part,
    PlanBudget, PlanOutcome, PlanStatus, Processor, Program, ProgramKind, RamStick, ResourceKey, ServerKind, Stall,
    Tier, plan,
};

const LOG: ResourceKey = ResourceKey(10);
const PLANK: ResourceKey = ResourceKey(11);
const STICK: ResourceKey = ResourceKey(12);
const CHEST: ResourceKey = ResourceKey(13);
const TORCH: ResourceKey = ResourceKey(14);
const COAL: ResourceKey = ResourceKey(15);
const BUCKET: ResourceKey = ResourceKey(16);
const MILK: ResourceKey = ResourceKey(17);
const CAKE: ResourceKey = ResourceKey(18);

fn craft(inputs: &[(ResourceKey, u128)], outputs: &[(ResourceKey, u128)]) -> Program {
    Program::new(ProgramKind::Craft, inputs.iter().copied(), outputs.iter().copied()).unwrap()
}

/// Bûche → 4 planches ; 2 planches → 4 bâtons ; 8 planches → 1 coffre ; charbon + bâton → 4 torches ;
/// 3 laits → 1 gâteau et 3 seaux vides.
fn programs() -> Vec<Program> {
    vec![
        craft(&[(LOG, 1)], &[(PLANK, 4)]),
        craft(&[(PLANK, 2)], &[(STICK, 4)]),
        craft(&[(PLANK, 8)], &[(CHEST, 1)]),
        craft(&[(COAL, 1), (STICK, 1)], &[(TORCH, 4)]),
        craft(&[(MILK, 3)], &[(CAKE, 1), (BUCKET, 3)]),
    ]
}

fn stock(items: &[(ResourceKey, u128)]) -> HashMap<ResourceKey, u128> {
    items.iter().copied().collect()
}

fn ready(outcome: PlanOutcome) -> nexus_engine::Plan {
    match outcome {
        PlanOutcome::Ready(plan) => plan,
        other => panic!("plan attendu, pas {other:?}"),
    }
}

// --- Calcul du plan ----------------------------------------------------------------------------

#[test]
fn a_plan_takes_the_stock_first_then_makes_the_rest() {
    let plan = ready(plan(CHEST, 2, &programs(), &stock(&[(PLANK, 10), (LOG, 5)]), PlanBudget::default()));
    // 16 planches : 10 en stock, 6 à faire avec 2 bûches (8 planches, 2 de trop).
    assert_eq!(plan.from_stock, [(LOG, 2), (PLANK, 10)]);
    let steps: Vec<(ResourceKey, u128)> = plan.steps.iter().map(|step| (step.program.product().0, step.executions)).collect();
    assert_eq!(steps, [(PLANK, 2), (CHEST, 2)]);
    // RAM : 12 objets pris au stock, 8 planches et 2 coffres fabriqués.
    assert_eq!(plan.ram, 12 + 8 + 2);
}

#[test]
fn a_plan_reuses_what_it_makes_in_excess() {
    // 2 torches : 1 charbon et 1 bâton ; le bâton vient de 2 planches (4 bâtons, 3 de trop),
    // les planches d'une bûche. 8 torches : 2 bâtons, toujours une seule exécution de bâtons.
    let plan = ready(plan(TORCH, 8, &programs(), &stock(&[(COAL, 2), (LOG, 1)]), PlanBudget::default()));
    let steps: Vec<(ResourceKey, u128)> = plan.steps.iter().map(|step| (step.program.product().0, step.executions)).collect();
    assert_eq!(steps, [(PLANK, 1), (STICK, 1), (TORCH, 2)]);
}

#[test]
fn a_plan_lists_what_is_missing() {
    let outcome = plan(CHEST, 3, &programs(), &stock(&[(PLANK, 8), (LOG, 2)]), PlanBudget::default());
    // 24 planches : 8 en stock, 8 de 2 bûches, il manque de quoi en faire 8 : 2 bûches.
    assert_eq!(outcome, PlanOutcome::Missing(vec![(LOG, 2)]));
    let outcome = plan(TORCH, 4, &programs(), &stock(&[(LOG, 1)]), PlanBudget::default());
    assert_eq!(outcome, PlanOutcome::Missing(vec![(COAL, 1)]));
}

#[test]
fn a_plan_tries_programs_by_priority_and_skips_those_it_cannot_feed() {
    let gold_chest = craft(&[(COAL, 8)], &[(CHEST, 1)]).with_priority(5);
    let mut all = programs();
    all.push(gold_chest.clone());
    // Le plus prioritaire d'abord, s'il a ses ingrédients.
    let plan_a = ready(plan(CHEST, 1, &all, &stock(&[(COAL, 8), (PLANK, 8)]), PlanBudget::default()));
    assert_eq!(plan_a.steps[0].program, gold_chest);
    // Sinon le suivant.
    let plan_b = ready(plan(CHEST, 1, &all, &stock(&[(PLANK, 8)]), PlanBudget::default()));
    assert_eq!(plan_b.steps[0].program.inputs(), [(PLANK, 8)]);
    // Sans rien, les manques sont ceux du plus prioritaire.
    assert_eq!(plan(CHEST, 1, &all, &stock(&[]), PlanBudget::default()), PlanOutcome::Missing(vec![(COAL, 8)]));
}

#[test]
fn a_plan_refuses_cycles_and_respects_its_budget() {
    // Une bûche se refait avec des planches : un cycle, refusé.
    let mut cyclic = programs();
    cyclic.push(craft(&[(PLANK, 4)], &[(LOG, 1)]));
    assert_eq!(plan(CHEST, 1, &cyclic, &stock(&[]), PlanBudget::default()), PlanOutcome::Missing(vec![(LOG, 2)]));
    let tiny = PlanBudget { steps: 2, deadline: None };
    assert_eq!(plan(TORCH, 4, &programs(), &stock(&[(COAL, 1), (LOG, 1)]), tiny), PlanOutcome::TooLong);
}

#[test]
fn a_program_needs_an_output_and_merges_its_duplicates() {
    assert!(Program::new(ProgramKind::Craft, [(LOG, 1)], []).is_none());
    assert!(Program::new(ProgramKind::Craft, [], [(LOG, 1)]).is_none());
    let program = Program::new(ProgramKind::Craft, [(PLANK, 1), (PLANK, 1), (LOG, 0)], [(STICK, 4)]).unwrap();
    assert_eq!(program.inputs(), [(PLANK, 2)]);
}

// --- Commandes ---------------------------------------------------------------------------------

/// Une baie (x = 0) avec un serveur de calcul (processeur basique, 512 Mo) et un serveur de
/// stockage avec un disque dur ; un onduleur créatif, un fabricateur niveau 1 avec tous les
/// programmes, puis un PC, collés en ligne.
struct Base {
    engine: Engine,
    rack: DeviceId,
    fabricator: DeviceId,
    pc: DeviceId,
}

fn base(items: &[(ResourceKey, u128)]) -> Base {
    let mut engine = engine();
    let rack = engine.place_device(at(0), DeviceKind::Rack).unwrap();
    engine.place_device(at(1), DeviceKind::CreativeUps).unwrap();
    let fabricator = engine.place_device(at(2), DeviceKind::Fabricator(Tier::One)).unwrap();
    let pc = engine.place_device(at(3), DeviceKind::Pc).unwrap();
    let parts = vec![Some(Part::Processor(Processor::Basic)), None, Some(Part::Ram(RamStick::Mb512)), None, None, None];
    engine.insert_compute_server(rack, 0, parts).unwrap();
    let disk = Medium::with_contents(MediumFamily::HardDrive, Tier::One, items.iter().copied());
    engine.insert_server(rack, 1, ServerKind::Storage, vec![Some(disk)]).unwrap();
    for (index, program) in programs().into_iter().enumerate() {
        engine.insert_program(fabricator, index, program).unwrap();
    }
    engine.tick(&mut Chests::default());
    Base { engine, rack, fabricator, pc }
}

fn amount(engine: &mut Engine, device: DeviceId, key: ResourceKey) -> u128 {
    engine.network_stock(device).get(&key).copied().unwrap_or(0)
}

fn order(engine: &mut Engine, pc: DeviceId, key: ResourceKey, amount: u128) -> OrderId {
    let plan = engine.request_plan(pc, key, amount).expect("relié");
    engine.launch(plan).expect("commande lancée")
}

/// Tous les objets du moteur : supports et commandes.
fn everything(engine: &Engine) -> BTreeMap<ResourceKey, u128> {
    let mut all = engine.order_items();
    for (_, device) in engine.devices() {
        for medium in device.slots().iter().flatten() {
            for (key, amount) in medium.contents() {
                *all.entry(key).or_insert(0) += amount;
            }
        }
    }
    all.retain(|_, amount| *amount > 0);
    all
}

/// Ce qu'il doit y avoir : le départ, plus ce que les crafts ont produit, moins ce qu'ils ont
/// consommé, moins ce qui est tombé au sol.
fn expected(engine: &Engine, start: &[(ResourceKey, u128)], dropped: &BTreeMap<ResourceKey, u128>) -> BTreeMap<ResourceKey, u128> {
    let mut all: BTreeMap<ResourceKey, i128> = start.iter().map(|&(key, amount)| (key, amount as i128)).collect();
    for (&key, crafted) in engine.crafted() {
        *all.entry(key).or_insert(0) += crafted.produced as i128 - crafted.consumed as i128;
    }
    for (&key, &amount) in dropped {
        *all.entry(key).or_insert(0) -= amount as i128;
    }
    all.into_iter().filter(|(_, amount)| *amount != 0).map(|(key, amount)| (key, u128::try_from(amount).expect("jamais négatif"))).collect()
}

fn run_until_done(engine: &mut Engine, id: OrderId, max_ticks: u32) -> u32 {
    for tick in 1..=max_ticks {
        let report = engine.tick(&mut Chests::default());
        if report.orders_done.contains(&id) {
            return tick;
        }
    }
    panic!("commande pas finie en {max_ticks} ticks : {:?}", engine.order(id));
}

#[test]
fn an_order_makes_and_delivers_what_was_asked() {
    let start = [(LOG, 3), (PLANK, 2)];
    let mut base = base(&start);
    let id = order(&mut base.engine, base.pc, CHEST, 1);
    // 8 planches : 2 en stock, 6 de 2 bûches. Réservées tout de suite.
    assert_eq!(amount(&mut base.engine, base.pc, LOG), 1);
    assert_eq!(amount(&mut base.engine, base.pc, PLANK), 0);
    assert_eq!(base.engine.order(id).unwrap().state(), OrderState::Running);
    // Fabricateur niveau 1 : un craft par seconde, trois crafts.
    let ticks = run_until_done(&mut base.engine, id, 200);
    assert!((60..=80).contains(&ticks), "{ticks} ticks");
    assert_eq!(amount(&mut base.engine, base.pc, CHEST), 1);
    // Les 2 planches de trop reviennent au stock.
    assert_eq!(amount(&mut base.engine, base.pc, PLANK), 2);
    assert_eq!(base.engine.orders().count(), 0);
    assert_eq!(everything(&base.engine), expected(&base.engine, &start, &BTreeMap::new()));
}

#[test]
fn by_products_go_to_the_network() {
    let start = [(MILK, 6)];
    let mut base = base(&start);
    let id = order(&mut base.engine, base.pc, CAKE, 2);
    run_until_done(&mut base.engine, id, 200);
    assert_eq!(amount(&mut base.engine, base.pc, CAKE), 2);
    assert_eq!(amount(&mut base.engine, base.pc, BUCKET), 6);
    assert_eq!(amount(&mut base.engine, base.pc, MILK), 0);
}

#[test]
fn a_launch_is_refused_without_ingredients_ram_or_a_ready_plan() {
    let mut base = base(&[(LOG, 1)]);
    let plan = base.engine.request_plan(base.pc, CHEST, 1).unwrap();
    assert_eq!(base.engine.plan_status(plan), Some(&PlanStatus::Done(PlanOutcome::Missing(vec![(LOG, 1)]))));
    assert_eq!(base.engine.launch(plan), Err(LaunchError::NotPossible));
    // 512 Mo de RAM : 200 bûches et 800 planches ne tiennent pas.
    let mut big = self::base(&[(LOG, 200)]);
    let plan = big.engine.request_plan(big.pc, PLANK, 800).unwrap();
    assert_eq!(big.engine.launch(plan), Err(LaunchError::NoRam));
    assert_eq!(amount(&mut big.engine, big.pc, LOG), 200, "rien n'a bougé");
}

#[test]
fn ingredients_gone_since_the_plan_trigger_a_new_plan() {
    let mut base = base(&[(PLANK, 8)]);
    let plan = base.engine.request_plan(base.pc, CHEST, 1).unwrap();
    // Le joueur prend des planches au PC entre le calcul et la confirmation.
    assert_eq!(base.engine.take_now(base.pc, PLANK, 1), 1);
    assert_eq!(base.engine.launch(plan), Err(LaunchError::StockChanged));
    assert_eq!(base.engine.plan_status(plan), Some(&PlanStatus::Done(PlanOutcome::Missing(vec![(LOG, 1)]))));
    assert_eq!(base.engine.put_back(base.pc, PLANK, 1), 1);
    // Recalculé à la main après le retour des planches : il passe.
    let plan = base.engine.request_plan(base.pc, CHEST, 1).unwrap();
    assert!(base.engine.launch(plan).is_ok());
}

#[test]
fn cancelling_returns_everything_even_mid_lot() {
    let start = [(LOG, 4)];
    let mut base = base(&start);
    let id = order(&mut base.engine, base.pc, CHEST, 2);
    run(&mut base.engine, &mut Chests::default(), 30);
    assert!(base.engine.cancel_order(id));
    assert_eq!(base.engine.order(id).unwrap().state(), OrderState::Cancelled);
    let ticks = run_until_done(&mut base.engine, id, 5);
    assert!(ticks <= 2);
    assert_eq!(everything(&base.engine), expected(&base.engine, &start, &BTreeMap::new()));
    // Une bûche a déjà fait ses planches au bout d'une seconde et demie.
    assert_eq!(amount(&mut base.engine, base.pc, PLANK), 4);
    assert_eq!(amount(&mut base.engine, base.pc, LOG), 3);
}

#[test]
fn an_order_waits_without_fabricator_and_says_why() {
    let start = [(PLANK, 8)];
    let mut base = base(&start);
    let removed = base.engine.remove_device(base.fabricator).unwrap();
    assert_eq!(removed.programs.len(), programs().len(), "les clés reviennent");
    let plan = base.engine.request_plan(base.pc, CHEST, 1).unwrap();
    // Plus de programme dans le réseau : pas de plan.
    assert!(matches!(base.engine.plan_status(plan), Some(PlanStatus::Done(PlanOutcome::Missing(_)))));
    // Un fabricateur avec les clés, puis on le retire après le lancement.
    let fabricator = base.engine.place_device(at(2), DeviceKind::Fabricator(Tier::One)).unwrap();
    for (index, program) in removed.programs.into_iter().enumerate() {
        base.engine.insert_program(fabricator, index, program).unwrap();
    }
    base.engine.tick(&mut Chests::default());
    let id = order(&mut base.engine, base.pc, CHEST, 1);
    run(&mut base.engine, &mut Chests::default(), 5);
    base.engine.remove_device(fabricator).unwrap();
    run(&mut base.engine, &mut Chests::default(), 30 * 20);
    assert_eq!(base.engine.order(id).unwrap().stall(), Some(Stall::NoFabricator));
    assert_eq!(everything(&base.engine), expected(&base.engine, &start, &BTreeMap::new()));
    // Un nouveau fabricateur, même sans clé : la commande a sa copie du programme.
    base.engine.place_device(at(2), DeviceKind::Fabricator(Tier::Two)).unwrap();
    run_until_done(&mut base.engine, id, 100);
    assert_eq!(amount(&mut base.engine, base.pc, CHEST), 1);
}

#[test]
fn breaking_the_rack_returns_what_its_orders_held() {
    // Un lecteur de bureau garde de la place dans le réseau une fois la baie cassée.
    let start = [(LOG, 4)];
    let mut base = base(&start);
    let drive = base.engine.place_device(at(4), DeviceKind::DesktopDrive).unwrap();
    base.engine.insert_medium(drive, 0, Medium::new(MediumFamily::Floppy, Tier::One)).unwrap();
    base.engine.tick(&mut Chests::default());
    let id = order(&mut base.engine, base.pc, CHEST, 2);
    run(&mut base.engine, &mut Chests::default(), 30);
    let removed = base.engine.remove_device(base.rack).unwrap();
    assert!(base.engine.order(id).is_none());
    assert!(removed.loose.is_empty(), "le lecteur a de la place : {:?}", removed.loose);
    let kinds: Vec<ServerKind> = removed.servers.iter().map(|server| server.kind).collect();
    assert_eq!(kinds, [ServerKind::Compute, ServerKind::Storage]);
    assert_eq!(removed.servers[0].parts.iter().flatten().count(), 2, "processeur et barrette reviennent");
    // Ce que la commande gardait est dans le lecteur ; le disque est parti avec la baie.
    let mut gone: BTreeMap<ResourceKey, u128> = BTreeMap::new();
    for medium in removed.servers.iter().flat_map(|server| server.media.iter().flatten()) {
        for (key, amount) in medium.contents() {
            *gone.entry(key).or_insert(0) += amount;
        }
    }
    assert!(everything(&base.engine).values().sum::<u128>() > 0, "le lecteur a reçu la commande");
    assert_eq!(everything(&base.engine), expected(&base.engine, &start, &gone));
}

#[test]
fn a_compute_server_with_orders_stays_in_its_rack() {
    let mut base = base(&[(PLANK, 8)]);
    let id = order(&mut base.engine, base.pc, CHEST, 1);
    assert!(base.engine.take_server(base.rack, 0).is_none(), "commande en cours");
    assert!(base.engine.take_part(base.rack, 0, 2).is_none(), "sa RAM sert");
    // Le processeur peut partir : la commande attend.
    assert_eq!(base.engine.take_part(base.rack, 0, 0), Some(Part::Processor(Processor::Basic)));
    run(&mut base.engine, &mut Chests::default(), 31 * 20);
    assert_eq!(base.engine.order(id).unwrap().stall(), Some(Stall::NoProcessor));
    base.engine.insert_part(base.rack, 0, 0, Part::Processor(Processor::Standard)).unwrap();
    run_until_done(&mut base.engine, id, 100);
    let server = base.engine.take_server(base.rack, 0).unwrap();
    assert_eq!(server.parts[0], Some(Part::Processor(Processor::Standard)));
}

#[test]
fn cores_and_fabricators_work_in_parallel() {
    let mut base = base(&[(LOG, 4)]);
    // Un deuxième fabricateur niveau 1 : 2 cœurs, 2 machines, 4 bûches en 2 secondes.
    base.engine.place_device(Pos3::new(2, 1, 0), DeviceKind::Fabricator(Tier::One)).unwrap();
    base.engine.tick(&mut Chests::default());
    let id = order(&mut base.engine, base.pc, PLANK, 16);
    let ticks = run_until_done(&mut base.engine, id, 200);
    assert!((40..=50).contains(&ticks), "{ticks} ticks");
}

#[test]
fn an_order_survives_a_save_and_reload() {
    let start = [(LOG, 4), (COAL, 2)];
    let mut base = base(&start);
    let id = order(&mut base.engine, base.pc, TORCH, 8);
    run(&mut base.engine, &mut Chests::default(), 25);
    let before = everything(&base.engine);
    let state = base.engine.state();
    let mut reloaded = Engine::from_state(Balance::default(), state.clone()).unwrap();
    assert_eq!(reloaded.state(), state, "relu à l'identique");
    assert_eq!(everything(&reloaded), before, "les lots sont repliés dans leur commande");
    run_until_done(&mut reloaded, id, 400);
    assert_eq!(amount(&mut reloaded, base.pc, TORCH), 8);
    assert_eq!(amount(&mut reloaded, base.pc, COAL), 0);
}

#[test]
fn nothing_is_created_or_lost_under_random_crafting() {
    let start = [(LOG, 40), (COAL, 10), (MILK, 9), (PLANK, 5)];
    let mut base = base(&start);
    let drive = base.engine.place_device(at(4), DeviceKind::DesktopDrive).unwrap();
    base.engine.insert_medium(drive, 0, Medium::new(MediumFamily::Cd, Tier::One)).unwrap();
    let mut dropped: BTreeMap<ResourceKey, u128> = BTreeMap::new();
    let mut seed: u64 = 0x5eed;
    let mut next = |bound: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % bound
    };
    let targets = [CHEST, TORCH, CAKE, STICK, PLANK];
    let mut fabricators = vec![(base.fabricator, at(2))];
    let mut ups_gone = false;
    for round in 0..400 {
        match next(10) {
            0..=2 => {
                let key = targets[next(targets.len() as u64) as usize];
                if let Some(plan) = base.engine.request_plan(base.pc, key, 1 + u128::from(next(6))) {
                    let _ = base.engine.launch(plan);
                    base.engine.forget_plan(plan);
                }
            }
            3 => {
                let orders: Vec<OrderId> = base.engine.orders().map(|(id, _)| id).collect();
                if let Some(&id) = orders.get(next(orders.len().max(1) as u64) as usize) {
                    base.engine.cancel_order(id);
                }
            }
            4 if !fabricators.is_empty() => {
                let (id, pos) = fabricators.remove(next(fabricators.len() as u64) as usize);
                let removed = base.engine.remove_device(id).unwrap();
                assert!(removed.loose.is_empty());
                let fabricator = base.engine.place_device(pos, DeviceKind::Fabricator(Tier::Two)).unwrap();
                for (index, program) in removed.programs.into_iter().enumerate() {
                    base.engine.insert_program(fabricator, index, program).unwrap();
                }
                fabricators.push((fabricator, pos));
            }
            5 => {
                let pos = Pos3::new(2, 1 + fabricators.len() as i32, 0);
                if base.engine.device_at(pos).is_none() {
                    // Un fabricateur relié par du cuivre au-dessus du premier.
                    let id = base.engine.place_device(pos, DeviceKind::Fabricator(Tier::One)).unwrap();
                    fabricators.push((id, pos));
                }
            }
            6 => {
                // L'onduleur, entre la baie et les fabricateurs, part et revient : plus
                // d'énergie, et le réseau coupé en deux.
                if ups_gone {
                    base.engine.place_device(at(1), DeviceKind::CreativeUps).unwrap();
                } else {
                    let ups = base.engine.device_at(at(1)).unwrap();
                    base.engine.remove_device(ups).unwrap();
                }
                ups_gone = !ups_gone;
            }
            _ => {}
        }
        run(&mut base.engine, &mut Chests::default(), 1 + next(30) as u32);
        assert_eq!(everything(&base.engine), expected(&base.engine, &start, &dropped), "manche {round}");
        if round == 350 {
            // Casser la baie à la fin : ce qui ne rentre pas dans le lecteur tombe au sol.
            let removed = base.engine.remove_device(base.rack).unwrap();
            for (key, amount) in removed.loose {
                *dropped.entry(key).or_insert(0) += amount;
            }
            for server in removed.servers {
                for medium in server.media.into_iter().flatten() {
                    for (key, amount) in medium.contents() {
                        *dropped.entry(key).or_insert(0) += amount;
                    }
                }
            }
            assert_eq!(base.engine.orders().count(), 0);
        }
    }
    assert!(base.engine.crafted().values().any(|crafted| crafted.produced > 0), "des crafts ont eu lieu");
}

type Pos3 = nexus_engine::Pos;

#[test]
fn in_game_the_plan_is_computed_on_a_worker() {
    let mut base = base(&[(PLANK, 8)]);
    base.engine.set_compute(nexus_engine::Compute::threads());
    let plan = base.engine.request_plan(base.pc, CHEST, 1).unwrap();
    // Le calcul part sur un worker : la commande attend son plan.
    match base.engine.launch(plan) {
        Err(LaunchError::Computing) => base.engine.wait_for_plans(),
        Ok(_) => panic!("le plan ne peut pas être prêt dans le même appel"),
        Err(other) => panic!("{other:?}"),
    }
    let id = base.engine.launch(plan).expect("plan prêt");
    run_until_done(&mut base.engine, id, 100);
    assert_eq!(amount(&mut base.engine, base.pc, CHEST), 1);
}

#[test]
fn an_export_port_orders_what_the_network_lacks() {
    use nexus_engine::{ExternalId, FilterRule, MatchMode, PortFilter, Side};
    let target = ExternalId(1);
    let mut base = base(&[(LOG, 8)]);
    let port = base.engine.place_port(at(4), DeviceKind::ExportPort(Tier::One), Side::Up).unwrap();
    let filter = PortFilter::new(true, [Some(FilterRule { key: CHEST, mode: MatchMode::Exact })]);
    base.engine.set_port(port, Side::Up, filter);
    base.engine.set_port_target(port, Some(target));
    assert!(base.engine.set_port_auto_order(port, true));
    // L'inventaire visé tient 2 objets.
    let mut chests = Chests::default();
    chests.limit.insert(target, 2);
    run(&mut base.engine, &mut chests, 30 * 20);
    assert_eq!(chests.amount(target, CHEST), 2, "2 coffres commandés puis poussés");
    assert_eq!(base.engine.orders().count(), 0);
    // Plein : plus rien n'est commandé.
    assert_eq!(base.engine.crafted().get(&CHEST).map(|c| c.produced), Some(2));
    assert!(!base.engine.set_port_auto_order(base.pc, true), "pas un port de sortie");
}
