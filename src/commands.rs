//! Commandes `/nexus` de débogage (jalon 0) : stock, état, entrée et sortie d'objets.

use mod_api::{
    Command, CommandArgumentValue, CommandSource, Flow, ItemResource, RegisterCommandsEvent,
    RunModCommandEvent, ServerHost, Text,
};
use nexus_engine::{
    Balance, Bandwidth, Blocked, Direction, KO_PER_MO, LaunchError, OrderId, OrderState, PlanOutcome, PlanStatus, Pos, Stall,
};

use crate::sharing;
use crate::world::World;

pub fn register(event: &mut RegisterCommandsEvent<'_>) {
    event.commands.extend([
        Command::new("nexus stock <pos:block_pos>"),
        Command::new("nexus info <pos:block_pos>"),
        Command::new("nexus insert <pos:block_pos> <item:item> <count:integer>"),
        Command::new("nexus extract <pos:block_pos> <item:item> <count:integer>"),
        // Débogage : remplir la réserve sans mod d'énergie installé.
        Command::op("nexus energy <pos:block_pos> <amount:integer>", 2),
        // Mesure de la porte du jalon 1 : garnir une baie et y ranger des milliers de types.
        Command::op("nexus fill <pos:block_pos> <types:integer>", 2),
        // Un même objet sur des dizaines de disquettes : le terminal n'en montre qu'une case.
        Command::op("nexus spread <pos:block_pos> <item:item>", 2),
        // Les valeurs d'équilibrage qui ne sont pas celles par défaut (config et data packs).
        Command::new("nexus balance"),
        // nexus-api : le réseau d'un appareil, vu comme un autre mod le voit.
        Command::new("nexus api <pos:block_pos>"),
        // Autocraft, en attendant l'onglet craft du PC : lancer, lister, annuler des commandes.
        Command::new("nexus craft <pos:block_pos> <item:item> <count:integer>"),
        Command::new("nexus orders <pos:block_pos>"),
        Command::new("nexus cancel <pos:block_pos> <order:integer>"),
        // Partage entre amis (spec 11.2).
        Command::new("nexus share invite <pos:block_pos>"),
        Command::new("nexus share join <pos:block_pos> <code:integer>"),
        Command::new("nexus share item <pos:block_pos> <item:item> <write:boolean>"),
        Command::new("nexus share item <pos:block_pos> <item:item> <write:boolean> <cap:integer>"),
        Command::new("nexus share unitem <pos:block_pos> <item:item>"),
        Command::new("nexus share machine <pos:block_pos>"),
        Command::new("nexus share cores <pos:block_pos> <count:integer>"),
        Command::new("nexus share cut <pos:block_pos>"),
        Command::new("nexus share list <pos:block_pos>"),
    ]);
}

pub fn run(world: &World, host: &mut dyn ServerHost, event: &mut RunModCommandEvent<'_>) -> Flow {
    let literals = &event.command.literals;
    if literals.first().map(String::as_str) != Some("nexus") {
        return Flow::Continue;
    }
    if literals.get(1).map(String::as_str) == Some("balance") {
        let _ = host.commands().feedback(Text::literal(balance(world)));
        return Flow::Cancel;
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
        Some("fill") => match event.command.argument("types") {
            Some(CommandArgumentValue::Integer(types)) => fill(world, host, dimension, pos, usize::try_from(*types).unwrap_or(0)),
            _ => "Nombre de types invalide.".to_owned(),
        },
        Some("craft") => match (event.command.argument("item"), event.command.argument("count")) {
            (Some(CommandArgumentValue::Item(stack)), Some(CommandArgumentValue::Integer(count))) => {
                craft(world, host, dimension, pos, ItemResource::of(stack), u128::try_from(*count).unwrap_or(0))
            }
            _ => "Objet ou quantité invalide.".to_owned(),
        },
        Some("orders") => orders(world, dimension, pos),
        Some("api") => crate::api::describe(host, dimension, pos),
        Some("share") => share(world, host, dimension, pos, event),
        Some("cancel") => match event.command.argument("order") {
            Some(CommandArgumentValue::Integer(order)) => cancel(world, dimension, u64::try_from(*order).unwrap_or(0)),
            _ => "Numéro de commande invalide.".to_owned(),
        },
        Some("spread") => match event.command.argument("item") {
            Some(CommandArgumentValue::Item(stack)) => spread(world, host, dimension, pos, ItemResource::of(stack)),
            _ => "Objet invalide.".to_owned(),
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

/// `/nexus share …` : le partage entre amis.
fn share(world: &World, host: &mut dyn ServerHost, dimension: &str, pos: Pos, event: &RunModCommandEvent<'_>) -> String {
    let integer = |name: &str| match event.command.argument(name) {
        Some(CommandArgumentValue::Integer(value)) => Some(i64::from(*value)),
        _ => None,
    };
    let item = match event.command.argument("item") {
        Some(CommandArgumentValue::Item(stack)) => world.item_key(host, dimension, &ItemResource::of(stack)),
        _ => None,
    };
    let verb = event.command.literals.get(2).map(String::as_str);
    // Régler un partage demande d'être le propriétaire du réseau (ou opérateur) ; lire, non.
    let mut claimed = None;
    if verb != Some("list") {
        let player = match &event.source {
            CommandSource::Player { player, .. } => Some(*player),
            _ => None,
        };
        match sharing::authorize(world, host, dimension, pos, player) {
            Ok(message) => claimed = message,
            Err(refusal) => return refusal,
        }
    }
    let message = match verb {
        Some("invite") => sharing::invite(world, dimension, pos),
        Some("join") => match integer("code") {
            Some(code) => sharing::join(world, host, dimension, pos, code),
            None => "Code invalide.".to_owned(),
        },
        Some("item") => {
            let write = matches!(event.command.argument("write"), Some(CommandArgumentValue::Boolean(true)));
            let cap = integer("cap").map(|cap| u128::try_from(cap.max(0)).unwrap_or(0));
            match item {
                Some(key) => sharing::share_item(world, dimension, pos, key, write, cap),
                None => "Objet invalide.".to_owned(),
            }
        }
        Some("unitem") => match item {
            Some(key) => sharing::unshare_item(world, dimension, pos, key),
            None => "Objet invalide.".to_owned(),
        },
        Some("machine") => sharing::toggle_machine(world, dimension, pos),
        Some("cores") => sharing::lend_cores(world, dimension, pos, integer("count").unwrap_or(0)),
        Some("cut") => sharing::cut(world, host, dimension, pos),
        Some("list") => {
            let owner = sharing::owner_of(world, &*host, dimension, pos).map_or(String::new(), |name| format!("Propriétaire : {name}\n"));
            format!("{owner}{}", sharing::list(world, dimension, pos))
        }
        _ => "Sous-commande inconnue.".to_owned(),
    };
    match claimed {
        Some(claimed) => format!("{claimed}\n{message}"),
        None => message,
    }
}

/// Calcule le plan et lance la commande tout de suite (sans montrer le plan d'abord).
fn craft(world: &World, host: &mut dyn ServerHost, dimension: &str, pos: Pos, item: ItemResource, count: u128) -> String {
    let Some(key) = world.item_key(host, dimension, &item) else { return "Objet sans identité.".to_owned() };
    world
        .with_level(dimension, |level| {
            let Some(device) = level.engine.device_at(pos) else { return "Aucun appareil Nexus à cette position.".to_owned() };
            let Some(plan) = level.engine.plan_now(device, key, count) else { return "Appareil hors réseau.".to_owned() };
            let names = |list: &[(nexus_engine::ResourceKey, u128)]| {
                list.iter().map(|&(key, amount)| format!("{amount} × {}", level.items.name(key))).collect::<Vec<_>>().join(", ")
            };
            let outcome = match level.engine.plan_status(plan) {
                Some(PlanStatus::Done(outcome)) => outcome.clone(),
                _ => return "Plan pas prêt.".to_owned(),
            };
            let mut launched = false;
            let message = match outcome {
                PlanOutcome::Missing(missing) => format!("Pas réalisable, il manque : {}", names(&missing)),
                PlanOutcome::TooLong => "Plan trop long à calculer.".to_owned(),
                PlanOutcome::Ready(ready) => match level.engine.launch(plan) {
                    Ok(order) => {
                        launched = true;
                        let steps: Vec<String> = ready
                            .steps
                            .iter()
                            .map(|step| format!("{} × {}", step.executions, level.items.name(step.program.product().0)))
                            .collect();
                        format!(
                            "Commande n°{} lancée ({} Mo de RAM). Pris au stock : {}. Crafts : {}.",
                            order.0,
                            ready.ram,
                            names(&ready.from_stock),
                            steps.join(", ")
                        )
                    }
                    Err(error) => format!("Commande refusée : {}", launch_error(error)),
                },
            };
            level.engine.forget_plan(plan);
            if launched {
                level.mark_dirty();
            }
            message
        })
        .unwrap_or_else(|| "Niveau pas encore chargé.".to_owned())
}

fn launch_error(error: LaunchError) -> &'static str {
    match error {
        LaunchError::NoRam => "pas de serveur de calcul avec assez de RAM libre",
        LaunchError::StockChanged => "le stock a changé, plan recalculé",
        LaunchError::NoNetwork => "hors réseau",
        LaunchError::NotPossible => "plan pas réalisable",
        LaunchError::Computing => "plan en cours de calcul",
        LaunchError::Unknown => "plan inconnu",
    }
}

fn stall_text(stall: Stall) -> &'static str {
    match stall {
        Stall::NoFabricator => "bloquée : pas de fabricateur",
        Stall::NoProcessor => "bloquée : pas de processeur",
        Stall::Unpowered => "bloquée : sans énergie",
        Stall::NoRoom => "bloquée : stockage plein",
        Stall::Waiting => "bloquée : en attente",
        Stall::NoAutomate => "bloquée : pas d'automate avec la clé",
        Stall::Unlucky => "bloquée : malchance",
        Stall::Overheated => "bloquée : baie en surchauffe",
    }
}

/// Les commandes du réseau de cet appareil.
fn orders(world: &World, dimension: &str, pos: Pos) -> String {
    world
        .with_level(dimension, |level| {
            let Some(device) = level.engine.device_at(pos) else { return "Aucun appareil Nexus à cette position.".to_owned() };
            let network = level.engine.topology().network_index(device);
            let ids: Vec<OrderId> = level.engine.orders().map(|(id, _)| id).collect();
            let mut lines = Vec::new();
            for id in ids {
                let Some(order) = level.engine.order(id) else { continue };
                let (rack, _) = order.server();
                if level.engine.topology().network_index(rack) != network {
                    continue;
                }
                let order = level.engine.order(id).expect("listée");
                let (key, amount) = order.target();
                let state = match (order.state(), order.stall()) {
                    (_, Some(stall)) => stall_text(stall).to_owned(),
                    (OrderState::Running, None) => "en cours".to_owned(),
                    (OrderState::Delivering, None) => "livraison".to_owned(),
                    (OrderState::Cancelled, None) => "annulée, rangement".to_owned(),
                };
                let steps: Vec<String> = order
                    .steps()
                    .iter()
                    .filter(|step| step.waiting + step.running > 0)
                    .map(|step| format!("{} : {} à faire, {} en route", level.items.name(step.program.product().0), step.waiting, step.running))
                    .collect();
                lines.push(format!("  n°{} : {amount} × {} — {state} ({} Mo) {}", id.0, level.items.name(key), order.ram(), steps.join(" ; ")));
            }
            if lines.is_empty() { "Aucune commande dans ce réseau.".to_owned() } else { format!("Commandes :\n{}", lines.join("\n")) }
        })
        .unwrap_or_else(|| "Niveau pas encore chargé.".to_owned())
}

fn cancel(world: &World, dimension: &str, order: u64) -> String {
    world
        .with_level(dimension, |level| {
            if level.engine.cancel_order(OrderId(order)) {
                level.mark_dirty();
                format!("Commande n°{order} annulée : ce qu'elle gardait retourne au stock.")
            } else {
                format!("Pas de commande n°{order}.")
            }
        })
        .unwrap_or_else(|| "Niveau pas encore chargé.".to_owned())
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
            match engine.cable(pos) {
                Some(nexus_engine::CableKind::Copper(tier)) => {
                    let distance = engine.topology().copper_distance(pos);
                    let limit = engine.balance().copper(tier);
                    lines.push(match distance {
                        Some(d) => format!("Câble cuivre {} : {} Mo/s, longueur {d}/{}", tier.number(), limit.bandwidth, limit.max_length),
                        None => format!("Câble cuivre {} : hors de portée (au-delà de {} blocs), ne transmet pas", tier.number(), limit.max_length),
                    });
                }
                Some(nexus_engine::CableKind::Fiber(tier)) => {
                    lines.push(format!("Fibre {} : {} Mo/s, sans longueur max", tier.number(), engine.balance().fiber(tier)));
                }
                Some(nexus_engine::CableKind::Bundle(from)) => {
                    let red = engine.topology().out_of_range().binary_search(&pos).is_ok();
                    let view = engine.topology().bundle(pos);
                    lines.push(match view {
                        _ if red => format!("Faisceau : au-delà de {} blocs ou sur une ramification, ne transmet pas", engine.balance().bundle_max_length),
                        Some(view) if view.total > 0 => format!("Faisceau (vient de {from:?}) : {} brins libres sur {}", view.free, view.total),
                        _ => format!("Faisceau (vient de {from:?}) : relié à aucun switch"),
                    });
                }
                None => {}
            }
            // Le réseau : celui de l'appareil, ou d'un appareil voisin du câble.
            let anchor = device.or_else(|| {
                engine.topology().networks().iter().find(|n| n.cables.contains(&pos)).and_then(|n| n.devices.first().copied())
            });
            let Some(anchor) = anchor else {
                lines.push("Pas de réseau ici.".to_owned());
                return lines.join("\n");
            };
            let energy = match engine.network_energy(anchor) {
                // Un onduleur créatif : la réserve est sans fond.
                energy if energy >= nexus_engine::CREATIVE_ENERGY / 2 => "illimitée".to_owned(),
                energy => format!("{energy} FE"),
            };
            let network = engine.topology().network_of(anchor).cloned().expect("appareil du moteur");
            lines.push(format!(
                "Réseau {} : {} appareil(s), {} câble(s), réserve {energy}",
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
                let label = match device.kind() {
                    nexus_engine::DeviceKind::DesktopDrive => "Lecteur".to_owned(),
                    nexus_engine::DeviceKind::Pc => "PC".to_owned(),
                    nexus_engine::DeviceKind::Rack => "Baie".to_owned(),
                    nexus_engine::DeviceKind::LargeRack => "Grande baie".to_owned(),
                    nexus_engine::DeviceKind::CreativeUps => "Onduleur créatif".to_owned(),
                    nexus_engine::DeviceKind::ImportPort(tier) => format!("Port d'entrée {}", tier.number()),
                    nexus_engine::DeviceKind::ExportPort(tier) => format!("Port de sortie {}", tier.number()),
                    nexus_engine::DeviceKind::Switch(tier) => {
                        let switch = engine.balance().switch(tier);
                        format!("Switch {} ports ({} Mo/s interne)", switch.ports, switch.bandwidth)
                    }
                    nexus_engine::DeviceKind::Fabricator(tier) => format!("Fabricateur {}", tier.number()),
                    nexus_engine::DeviceKind::Automate => "Automate".to_owned(),
                    nexus_engine::DeviceKind::Scheduler => "Planificateur".to_owned(),
                    nexus_engine::DeviceKind::Ups(tier) => format!("Onduleur {}", tier.number()),
                    nexus_engine::DeviceKind::Exchanger => "Échangeur".to_owned(),
                    nexus_engine::DeviceKind::AccessPoint(tier) => format!("Borne Wi-Fi {}", tier.number()),
                    nexus_engine::DeviceKind::Charger => "Chargeur".to_owned(),
                    nexus_engine::DeviceKind::Satellite => {
                        if device.linked() { "Antenne satellite (liée)".to_owned() } else { "Antenne satellite".to_owned() }
                    }
                };
                if let Some(port) = device.port() {
                    let cells: Vec<String> = port
                        .filter()
                        .cells()
                        .iter()
                        .flatten()
                        .map(|rule| match &rule.mode {
                            nexus_engine::MatchMode::Exact => level.items.name(rule.key),
                            nexus_engine::MatchMode::Mod => format!("@{}", level.items.name(rule.key)),
                            nexus_engine::MatchMode::Tag(tag) => format!("#{tag}"),
                        })
                        .collect();
                    let state = match port.transfer() {
                        Some(_) => "au travail".to_owned(),
                        None => format!("regarde toutes les {} ticks", port.idle_delay()),
                    };
                    let rule = match device.kind() {
                        nexus_engine::DeviceKind::ExportPort(_) => "pousse",
                        _ if port.filter().whitelist => "prend seulement",
                        _ => "prend tout sauf",
                    };
                    lines.push(format!("{label} vers {:?}, {rule} [{}], {state}", port.face(), cells.join(" | ")));
                }
                let servers: Vec<String> = device
                    .servers()
                    .iter()
                    .map(|server| server.map_or("vide".to_owned(), |kind| format!("{kind:?}")))
                    .collect();
                let servers = if servers.is_empty() { String::new() } else { format!(", serveurs [{}]", servers.join(" | ")) };
                let media: Vec<&String> = media.iter().filter(|text| *text != "vide").collect();
                let state = match () {
                    _ if device.overheated() => "en pause (surchauffe)",
                    _ if device.powered() => "alimenté",
                    _ => "en pause (énergie)",
                };
                let heat = engine.rack_heat(id).map_or(String::new(), |heat| {
                    format!(
                        ", {:.1} °C (+{:.1} / −{:.1}, vitesse {} %)",
                        heat.temperature as f64 / 10.0,
                        heat.produced as f64 / 10.0,
                        heat.dissipated as f64 / 10.0,
                        heat.speed
                    )
                });
                lines.push(format!(
                    "{label} : {state}{heat}{servers}, supports [{}]",
                    media.iter().map(|text| text.as_str()).collect::<Vec<_>>().join(" | ")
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

/// Débogage : remplit les emplacements libres de la baie en `pos` de serveurs avancés pleins de
/// disques durs niveau 3, puis y range `types` objets de test tous différents (un objet du jeu
/// renommé « Test n »), en quantités variées. Sans cadence : c'est un outil de mesure.
fn fill(world: &World, host: &mut dyn ServerHost, dimension: &str, pos: Pos, types: usize) -> String {
    const BASES: [&str; 12] = [
        "minecraft:paper", "minecraft:stone", "minecraft:diamond", "minecraft:iron_ingot",
        "minecraft:oak_log", "minecraft:redstone", "minecraft:emerald", "minecraft:apple",
        "minecraft:book", "minecraft:brick", "minecraft:clay_ball", "minecraft:feather",
    ];
    let host_view: &dyn mod_api::Host = host;
    let keys: Vec<mod_api::ItemKey> =
        BASES.iter().filter_map(|id| mod_api::Identifier::parse(id).ok().and_then(|id| host_view.item_key(&id))).collect();
    if keys.is_empty() {
        return "Objets de base introuvables.".to_owned();
    }
    let mut stacks = Vec::with_capacity(types);
    for index in 0..types {
        let Some(mut stack) = mod_api::ItemStack::new(keys[index % keys.len()], 1) else { continue };
        let name = Text::literal(format!("Test {index:05}"));
        if stack.set_display(host_view, Some(&name), &[]).is_ok() {
            stacks.push(stack);
        }
    }
    let identities: Vec<(mod_api::Compound, ItemResource)> = stacks
        .iter()
        .filter_map(|stack| {
            let resource = ItemResource::of(stack);
            crate::items::identity(host_view, &resource).map(|identity| (identity, resource))
        })
        .collect();
    world
        .with_level(dimension, |level| {
            let Some(rack) = level.engine.device_at(pos) else {
                return "Aucun appareil Nexus à cette position.".to_owned();
            };
            let free: Vec<usize> = match level.engine.device(rack) {
                Some(device) => device.servers().iter().enumerate().filter(|(_, s)| s.is_none()).map(|(i, _)| i).collect(),
                None => Vec::new(),
            };
            for index in &free {
                let media = (0..8)
                    .map(|_| Some(nexus_engine::Medium::new(nexus_engine::MediumFamily::HardDrive, nexus_engine::Tier::Three)))
                    .collect();
                let _ = level.engine.insert_server(rack, *index, nexus_engine::ServerKind::AdvancedStorage, media);
            }
            let mut stored = 0;
            for (index, (identity, resource)) in identities.into_iter().enumerate() {
                let key = level.items.key(identity, Some(resource));
                let amount = (index as u128 * 37) % 5_000 + 1;
                if level.engine.put_back(rack, key, amount) > 0 {
                    stored += 1;
                }
            }
            level.mark_dirty();
            format!("{} serveurs ajoutés, {stored} types rangés sur {types}.", free.len())
        })
        .unwrap_or_else(|| "Niveau pas encore chargé.".to_owned())
}

/// Débogage : garnit les emplacements libres de la baie en `pos` de serveurs avancés à
/// disquettes niveau 1, chacune remplie aux trois quarts de cet objet. Un même type se retrouve
/// sur des dizaines de supports : le terminal doit n'en montrer qu'une case.
fn spread(world: &World, host: &mut dyn ServerHost, dimension: &str, pos: Pos, resource: ItemResource) -> String {
    use nexus_engine::{Medium, MediumFamily, ServerKind, Tier};
    let Some(identity) = crate::items::identity(host, &resource) else {
        return "Objet sans identité lisible.".to_owned();
    };
    world
        .with_level(dimension, |level| {
            let Some(rack) = level.engine.device_at(pos) else {
                return "Aucun appareil Nexus à cette position.".to_owned();
            };
            let free: Vec<usize> = match level.engine.device(rack) {
                Some(device) => device.servers().iter().enumerate().filter(|(_, s)| s.is_none()).map(|(i, _)| i).collect(),
                None => Vec::new(),
            };
            let key = level.items.key(identity, Some(resource));
            let mut media = 0;
            let mut items = 0;
            for index in &free {
                let balance = level.engine.balance();
                let floppies: Vec<Option<Medium>> = (0..ServerKind::AdvancedStorage.media())
                    .map(|_| {
                        let mut floppy = Medium::new(MediumFamily::Floppy, Tier::One);
                        let amount = floppy.capacity(balance) * 3 / 4;
                        items += floppy.insert(balance, key, amount);
                        media += 1;
                        Some(floppy)
                    })
                    .collect();
                if level.engine.insert_server(rack, *index, ServerKind::AdvancedStorage, floppies).is_err() {
                    return "Cet appareil n'est pas une baie.".to_owned();
                }
            }
            level.mark_dirty();
            format!("{} serveurs ajoutés : {items} objets répartis sur {media} disquettes.", free.len())
        })
        .unwrap_or_else(|| "Niveau pas encore chargé.".to_owned())
}

/// L'équilibrage en vigueur, clé par clé, là où il diffère des valeurs par défaut.
fn balance(world: &World) -> String {
    let (_, balance) = world.balance.current();
    let changed = Balance::default().differences(&balance);
    if changed.is_empty() {
        return "Équilibrage : toutes les valeurs par défaut.".to_owned();
    }
    let mut lines = vec![format!("Équilibrage : {} valeur(s) changée(s).", changed.len())];
    lines.extend(changed.into_iter().map(|(key, default, value)| format!("{key} = {value} (défaut : {default})")));
    lines.join("\n")
}
