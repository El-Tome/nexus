//! Commandes `/nexus` de débogage (jalon 0) : stock, état, entrée et sortie d'objets.

use mod_api::{
    Command, CommandArgumentValue, CommandSource, Flow, ItemResource, RegisterCommandsEvent,
    RunModCommandEvent, ServerHost, Text,
};
use nexus_engine::{Bandwidth, Blocked, Direction, KO_PER_MO, Pos};

use crate::world::World;

pub fn register(event: &mut RegisterCommandsEvent<'_>) {
    event.commands.extend([
        Command::new("nexus stock <pos:block_pos>"),
        Command::new("nexus info <pos:block_pos>"),
        Command::new("nexus insert <pos:block_pos> <item:item> <count:integer>"),
        Command::new("nexus extract <pos:block_pos> <item:item> <count:integer>"),
        // Débogage : remplir la réserve sans mod d'énergie installé.
        Command::op("nexus energy <pos:block_pos> <amount:integer>", 2),
    ]);
}

pub fn run(world: &World, host: &mut dyn ServerHost, event: &mut RunModCommandEvent<'_>) -> Flow {
    let literals = &event.command.literals;
    if literals.first().map(String::as_str) != Some("nexus") {
        return Flow::Continue;
    }
    let Some(CommandArgumentValue::BlockPos([x, y, z])) = event.command.argument("pos") else {
        return Flow::Continue;
    };
    let pos = Pos::new(*x, *y, *z);
    let dimension = host.dimension();
    let message = match literals.get(1).map(String::as_str) {
        Some("stock") => stock(world, dimension, pos),
        Some("info") => info(world, dimension, pos),
        Some("energy") => match event.command.argument("amount") {
            Some(CommandArgumentValue::Integer(amount)) => {
                let accepted = world.feed_energy(dimension, pos, u64::try_from(*amount).unwrap_or(0));
                format!("{accepted} FE acceptés par le réseau.")
            }
            _ => "Quantité invalide.".to_owned(),
        },
        Some(verb @ ("insert" | "extract")) => {
            let player = match &event.source {
                CommandSource::Player { player, .. } => Some(player.uuid()),
                _ => None,
            };
            let item = match event.command.argument("item") {
                Some(CommandArgumentValue::Item(stack)) => Some(ItemResource::of(stack)),
                _ => None,
            };
            let count = match event.command.argument("count") {
                Some(CommandArgumentValue::Integer(count)) => u128::try_from(*count).ok(),
                _ => None,
            };
            match (player, item, count) {
                (Some(player), Some(item), Some(count)) => {
                    let direction = if verb == "insert" { Direction::Import } else { Direction::Export };
                    transfer(world, host, dimension, pos, player, &item, count, direction)
                }
                (None, _, _) => "Commande réservée aux joueurs.".to_owned(),
                _ => "Objet ou quantité invalide.".to_owned(),
            }
        }
        _ => return Flow::Continue,
    };
    let _ = host.commands().feedback(Text::literal(message));
    Flow::Cancel
}

fn stock(world: &World, dimension: &str, pos: Pos) -> String {
    world
        .with_level(dimension, |level| {
            let Some(device) = level.engine.device_at(pos) else {
                return "Aucun appareil Nexus à cette position.".to_owned();
            };
            let stock = level.engine.network_stock(device);
            if stock.is_empty() {
                return "Le réseau est vide.".to_owned();
            }
            let total: u128 = stock.values().sum();
            let lines: Vec<String> = stock.iter().map(|(&key, amount)| format!("  {} × {amount}", level.items.name(key))).collect();
            format!("Stock du réseau ({total} objets, {} types) :\n{}", stock.len(), lines.join("\n"))
        })
        .unwrap_or_else(|| "Niveau pas encore chargé.".to_owned())
}

/// Un nombre en dixièmes, avec une virgule : 83 → « 8,3 », 100 → « 10 ».
fn tenths(value: u64) -> String {
    match value % 10 {
        0 => format!("{}", value / 10),
        rest => format!("{},{rest}", value / 10),
    }
}

/// « 10 objets/s, 2 Mo/s », ou « 8,3 objets/s, 1,6/2 Mo/s (câble saturé) » quand la machine
/// n'obtient pas toute sa bande passante.
fn bandwidth_text(bandwidth: Bandwidth) -> String {
    let speed = tenths(bandwidth.tenths_per_second());
    let demand = tenths(bandwidth.demand * 10 / KO_PER_MO);
    if bandwidth.granted >= bandwidth.demand {
        format!("{speed} objets/s, {demand} Mo/s")
    } else {
        let granted = tenths(bandwidth.granted * 10 / KO_PER_MO);
        format!("{speed} objets/s, {granted}/{demand} Mo/s (câble saturé)")
    }
}

fn blocked_text(blocked: Blocked) -> &'static str {
    match blocked {
        Blocked::NoRoom => "pas de place",
        Blocked::NothingToMove => "rien à déplacer",
        Blocked::Unpowered => "pas d'énergie",
    }
}

fn info(world: &World, dimension: &str, pos: Pos) -> String {
    world
        .with_level(dimension, |level| {
            let engine = &mut level.engine;
            let device = engine.device_at(pos);
            let mut lines = Vec::new();
            if let Some(cable) = engine.cable(pos) {
                let distance = engine.topology().copper_distance(pos);
                let nexus_engine::CableKind::Copper(tier) = cable;
                let limit = engine.balance().copper(tier);
                lines.push(match distance {
                    Some(d) => format!("Câble cuivre {} : {} Mo/s, longueur {d}/{}", tier.number(), limit.bandwidth, limit.max_length),
                    None => format!("Câble cuivre {} : hors de portée (au-delà de {} blocs), ne transmet pas", tier.number(), limit.max_length),
                });
            }
            // Le réseau : celui de l'appareil, ou d'un appareil voisin du câble.
            let anchor = device.or_else(|| {
                engine.topology().networks().iter().find(|n| n.cables.contains(&pos)).and_then(|n| n.devices.first().copied())
            });
            let Some(anchor) = anchor else {
                lines.push("Pas de réseau ici.".to_owned());
                return lines.join("\n");
            };
            let energy = engine.network_energy(anchor);
            let network = engine.topology().network_of(anchor).cloned().expect("appareil du moteur");
            lines.push(format!(
                "Réseau {} : {} appareil(s), {} câble(s), réserve {energy} FE",
                network.id.map_or("sans identifiant".to_owned(), |id| format!("n°{}", id.0)),
                network.devices.len(),
                network.cables.len(),
            ));
            if let Some(id) = device {
                let device = engine.device(id).expect("appareil listé");
                let media: Vec<String> = device
                    .slots()
                    .iter()
                    .map(|slot| match slot {
                        Some(m) => format!("{:?} {} : {}/{}", m.family(), m.tier().number(), m.used(), m.capacity(engine.balance())),
                        None => "vide".to_owned(),
                    })
                    .collect();
                lines.push(format!(
                    "Lecteur : {}, supports [{}]",
                    if device.powered() { "alimenté" } else { "en pause (énergie)" },
                    media.join(" | ")
                ));
            }
            for (id, transfer) in engine.transfers().filter(|(_, t)| network.devices.contains(&t.device)) {
                let state = match (transfer.blocked, transfer.bandwidth) {
                    (Some(blocked), _) => format!("bloqué : {}", blocked_text(blocked)),
                    (None, Some(bandwidth)) => bandwidth_text(bandwidth),
                    (None, None) => "en attente".to_owned(),
                };
                lines.push(format!(
                    "Transfert {} {} {} : {} déplacés, {} restants, {state}",
                    id.0,
                    if transfer.direction == Direction::Import { "entrée" } else { "sortie" },
                    level.items.name(transfer.key),
                    transfer.moved,
                    transfer.remaining,
                ));
            }
            lines.join("\n")
        })
        .unwrap_or_else(|| "Niveau pas encore chargé.".to_owned())
}

#[allow(clippy::too_many_arguments)]
fn transfer(
    world: &World,
    host: &mut dyn ServerHost,
    dimension: &str,
    pos: Pos,
    player: u128,
    item: &ItemResource,
    count: u128,
    direction: Direction,
) -> String {
    let Some(key) = world.item_key(host, dimension, item) else {
        return "Objet inconnu.".to_owned();
    };
    world
        .with_level(dimension, |level| {
            let Some(device) = level.engine.device_at(pos) else {
                return "Aucun appareil Nexus à cette position.".to_owned();
            };
            let inventory = level.player_inventory(player);
            let started = match direction {
                Direction::Import => level.engine.import(device, inventory, key, count),
                Direction::Export => level.engine.export(device, inventory, key, count),
            };
            match started {
                Some(id) => format!("Transfert {} lancé : {count} × {}.", id.0, level.items.name(key)),
                None => "Transfert refusé.".to_owned(),
            }
        })
        .unwrap_or_else(|| "Niveau pas encore chargé.".to_owned())
}
