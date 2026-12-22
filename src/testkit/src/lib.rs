//! Nexus Testkit : un mod qui joue « l'autre mod » pour éprouver Nexus (porte du jalon 3).
//!
//! - Le **broyeur** est une machine d'un autre mod : un caillou entre par la case 0, un gravier
//!   sort par la case 1, un toutes les 10 ticks. Il n'expose que `ITEMS` ; un automate de Nexus
//!   le sert sans code dédié.
//! - Le **générateur** pousse 200 FE par tick par la capacité `ENERGY` dans chaque bloc voisin
//!   qui en prend : un réseau Nexus s'en alimente sans onduleur créatif.
//! - Les commandes `/testkit` sont un addon : elles passent par `nexus-api` (la capacité
//!   `nexus:network`), depuis un mod compilé à part.

use mod_api::{
    BlockEntityPart, BlockPart, BlockEntityTickEvent, BlockEntityTickReply, BlockEntityTicksEvent, Command, CommandArgumentValue,
    CommandSource, Direction, Flow, Hand, Hooks, Host, HostTransaction, Identifier, ItemPlace, ItemResource, ItemStack,
    ModContainer, Registrar, RegisterCommandsEvent, RegistrationContext, RunModCommandEvent, ServerHost, Text, ENERGY,
};
use nexus::NETWORK;

#[derive(Default)]
struct Testkit;

/// Ticks pour broyer un caillou.
const GRIND_TICKS: i32 = 10;
/// FE poussés par tick dans chaque voisin.
const GENERATOR_FE: u32 = 200;

#[mod_api::horizon_mod]
impl Hooks for Testkit {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        let grinder_type = r.block_entity_type("grinder").blocks(&["grinder"]).build();
        r.block_entity_part(&grinder_type, Grinder).expect("type du broyeur");
        let grinder = r.block_key("nexus_testkit:grinder");
        r.block_container(
            &grinder,
            ModContainer { slots: 2, faces: std::array::from_fn(|_| vec![0, 1]), inputs: vec![0], outputs: vec![1], menu: None, facing: None },
        );
        let generator_type = r.block_entity_type("generator").blocks(&["generator"]).build();
        r.block_entity_part(&generator_type, Generator).expect("type du générateur");
    }

    fn register_commands(&self, _: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        event.commands.extend([
            Command::new("testkit stock <pos:block_pos>"),
            Command::new("testkit take <pos:block_pos> <item:item> <count:integer>"),
            Command::new("testkit put <pos:block_pos> <count:integer>"),
            Command::new("testkit craft <pos:block_pos> <item:item> <count:integer>"),
            Command::new("testkit order <pos:block_pos> <order:integer>"),
        ]);
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut RunModCommandEvent<'_>) -> Flow {
        if event.command.literals.first().map(String::as_str) != Some("testkit") {
            return Flow::Continue;
        }
        let message = command(host, event);
        let _ = host.commands().feedback(Text::literal(message));
        Flow::Cancel
    }
}

fn item(host: &dyn Host, id: &str) -> Option<ItemStack> {
    ItemStack::new(host.item_key(&Identifier::parse(id).ok()?)?, 1)
}

fn is(host: &dyn Host, stack: &Option<ItemStack>, id: &str) -> bool {
    let key = Identifier::parse(id).ok().and_then(|id| host.item_key(&id));
    stack.as_ref().is_some_and(|stack| Some(stack.item()) == key)
}

struct Grinder;

#[mod_api::horizon_part]
impl BlockPart for Grinder {}

#[mod_api::horizon_part]
impl BlockEntityPart for Grinder {
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// Un caillou en case 0 et de la place en case 1 : le broyage avance ; au bout, un caillou
    /// de moins, un gravier de plus.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let entity = &mut *event.entity;
        if entity.items.len() < 2 {
            entity.items.resize(2, None);
        }
        let input_ok = is(host, &entity.items[0], "minecraft:cobblestone");
        let output_ok = entity.items[1].is_none() || (is(host, &entity.items[1], "minecraft:gravel") && entity.items[1].as_ref().is_some_and(|s| s.count() < 64));
        if entity.data.is_empty() {
            entity.data.push(0);
        }
        if !input_ok || !output_ok {
            if entity.data[0] != 0 {
                entity.data[0] = 0;
            } else {
                *event.reply = BlockEntityTickReply::Unchanged;
            }
            return;
        }
        entity.data[0] += 1;
        if entity.data[0] < GRIND_TICKS {
            return;
        }
        entity.data[0] = 0;
        let Some(gravel) = item(host, "minecraft:gravel") else { return };
        let input = entity.items[0].as_mut().expect("vérifié");
        let left = input.count() - 1;
        if left == 0 {
            entity.items[0] = None;
        } else {
            let _ = input.set_count(left);
        }
        match entity.items[1].as_mut() {
            Some(output) => {
                let count = output.count() + 1;
                let _ = output.set_count(count);
            }
            None => entity.items[1] = Some(gravel),
        }
    }
}

struct Generator;

#[mod_api::horizon_part]
impl BlockPart for Generator {}

#[mod_api::horizon_part]
impl BlockEntityPart for Generator {
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// Pousse de l'énergie dans chaque voisin qui en prend, par `ENERGY`.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        let [x, y, z] = event.pos;
        let sides = [
            ([x, y - 1, z], Direction::Up),
            ([x, y + 1, z], Direction::Down),
            ([x, y, z - 1], Direction::South),
            ([x, y, z + 1], Direction::North),
            ([x - 1, y, z], Direction::East),
            ([x + 1, y, z], Direction::West),
        ];
        for (pos, side) in sides {
            let Some(handler) = level.capability(host, &ENERGY, pos, Some(side)) else { continue };
            let _: Result<u32, ()> = host.transaction(|host, tx| Ok(handler.insert(host, tx, GENERATOR_FE)));
        }
    }
}

/// `/testkit …` : le réseau Nexus de l'appareil visé, par `nexus-api`.
fn command(host: &mut dyn ServerHost, event: &RunModCommandEvent<'_>) -> String {
    let Some(CommandArgumentValue::BlockPos(pos)) = event.command.argument("pos") else { return "Position invalide.".to_owned() };
    let pos = *pos;
    let Some(level) = host.level(host.dimension()) else { return "Niveau introuvable.".to_owned() };
    let Some(network) = level.capability(host, &NETWORK, pos, None) else {
        return "Pas d'appareil Nexus ici : nexus:network ne répond pas.".to_owned();
    };
    let player = match &event.source {
        CommandSource::Player { player, .. } => Some(*player),
        _ => None,
    };
    let count = match event.command.argument("count") {
        Some(CommandArgumentValue::Integer(count)) => u128::try_from(*count).unwrap_or(0),
        _ => 0,
    };
    let resource = match event.command.argument("item") {
        Some(CommandArgumentValue::Item(stack)) => Some(ItemResource::of(stack)),
        _ => None,
    };
    match event.command.literals.get(1).map(String::as_str) {
        Some("stock") => {
            let stock = network.stock(host);
            let total: u128 = stock.iter().map(|(_, amount)| amount).sum();
            let id = network.network_id(host).map_or("?".to_owned(), |id| id.to_string());
            format!("[nexus-api] réseau n°{id} : {} types, {total} objets, {} FE", stock.len(), network.energy(host))
        }
        Some("take") => {
            let (Some(player), Some(resource)) = (player, resource) else { return "Joueur et objet requis.".to_owned() };
            match network.extract(host, &resource, count) {
                Ok(taken) => {
                    give(host, player.uuid(), &resource, taken);
                    format!("[nexus-api] {taken} objet(s) sortis du réseau.")
                }
                Err(error) => format!("[nexus-api] refusé : {error:?}"),
            }
        }
        Some("put") => {
            // La main d'abord (transaction validée), puis le réseau, puis le reste revient.
            let Some(player) = player else { return "Joueur requis.".to_owned() };
            let place = ItemPlace::PlayerHand { player: player.uuid(), hand: Hand::Main };
            let Some(stack) = place.stack(host) else { return "Main vide.".to_owned() };
            let resource = ItemResource::of(&stack);
            let want = u32::try_from(count).unwrap_or(u32::MAX).min(stack.count());
            let taken: Result<u32, ()> = host.transaction(|host, tx| {
                let taken = place.extract(host, tx, &resource, want);
                if taken == want { Ok(taken) } else { Err(()) }
            });
            let Ok(taken) = taken else { return "La main n'a pas donné ses objets.".to_owned() };
            match network.insert(host, &resource, u128::from(taken)) {
                Ok(stored) => {
                    give(host, player.uuid(), &resource, u128::from(taken) - stored);
                    format!("[nexus-api] {stored} objet(s) rangés dans le réseau.")
                }
                Err(error) => {
                    give(host, player.uuid(), &resource, u128::from(taken));
                    format!("[nexus-api] refusé : {error:?}")
                }
            }
        }
        Some("craft") => {
            let Some(resource) = resource else { return "Objet requis.".to_owned() };
            match network.request_craft(host, &resource, count) {
                Ok(order) => format!("[nexus-api] commande n°{order} lancée."),
                Err(error) => format!("[nexus-api] refusé : {error:?}"),
            }
        }
        Some("order") => {
            let id = match event.command.argument("order") {
                Some(CommandArgumentValue::Integer(id)) => u64::try_from(*id).unwrap_or(0),
                _ => 0,
            };
            match network.order(host, id) {
                Some(order) => format!("[nexus-api] commande n°{} : {:?}, {} craft(s) restants", order.id, order.state, order.remaining),
                None => "[nexus-api] commande finie ou inconnue.".to_owned(),
            }
        }
        _ => "Sous-commande inconnue.".to_owned(),
    }
}

/// Donne `amount` objets au joueur, par piles ; ce qu'il ne peut pas prendre tombe à ses pieds
/// (`give_stack` s'en charge).
fn give(host: &mut dyn ServerHost, player: u128, resource: &ItemResource, amount: u128) {
    let Some(target) = host.player(player) else { return };
    let mut left = amount;
    while left > 0 {
        let Some(mut stack) = resource.to_stack(64) else { return };
        let count = u32::try_from(left.min(64)).unwrap_or(64);
        if stack.set_count(count).is_err() {
            return;
        }
        let _ = target.give_stack(host, stack);
        left -= u128::from(count);
    }
}
