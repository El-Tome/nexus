//! L'onglet programmes du terminal, côté serveur (spec 7.1) : la grille d'établi de chaque
//! joueur, la recette qu'elle donne, et l'écriture d'un programme sur une clé USB vierge.
//!
//! La grille est fantôme : un clic y copie l'objet porté par la souris, à l'unité, sans le
//! prendre. La recette vient du jeu (`recipe_for` sur `minecraft:crafting`), avec ses restes
//! (un seau vide après un gâteau) : ils deviennent les sous-produits du programme.

use mod_api::{Compound, Identifier, ItemResource, ItemStack, RecipeInput, RecipeMatch, ServerHost, Tag};
use nexus_engine::ProgramKind;

use crate::items;
use crate::log;
use crate::net::{self, ProgramUpdate};
use crate::persist::ProgramRecord;

/// Ce qui vient de se passer, montré sous la grille.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Notice {
    None = 0,
    Written = 1,
    NoBlankKey = 2,
    NoRecipe = 3,
    InventoryFull = 4,
}

impl Notice {
    /// La clé de traduction et le texte par défaut.
    pub fn text(code: u8) -> Option<(&'static str, &'static str)> {
        match code {
            1 => Some(("nexus.program.written", "Clé écrite")),
            2 => Some(("nexus.program.no_blank_key", "Pas de clé vierge")),
            3 => Some(("nexus.program.no_recipe", "Pas de recette")),
            4 => Some(("nexus.program.inventory_full", "Inventaire plein")),
            _ => None,
        }
    }
}

/// Une grille vide.
pub fn empty_grid() -> Vec<Option<ItemStack>> {
    vec![None; 9]
}

/// La recette d'établi de cette grille, si elle en a une.
pub fn recipe(host: &dyn ServerHost, grid: &[Option<ItemStack>]) -> Option<RecipeMatch> {
    let level = host.level(host.dimension())?;
    let crafting = Identifier::parse("minecraft:crafting").ok()?;
    let input = RecipeInput::Crafting { width: 3, height: 3, slots: grid.to_vec() };
    level.recipe_for(host, &crafting, &input).ok().flatten()
}

/// Envoie au joueur sa grille et ce qu'elle fabrique.
pub fn send(host: &mut dyn ServerHost, player: u128, grid: &[Option<ItemStack>], notice: Notice) {
    let result = recipe(host, grid).map(|found| found.output);
    let nbt = |stack: &ItemStack| stack.to_nbt(host).and_then(|nbt| Tag::Compound(nbt).to_network_bytes().ok());
    let update = ProgramUpdate {
        grid: grid.iter().map(|cell| cell.as_ref().and_then(nbt)).collect(),
        result: result.as_ref().and_then(nbt),
        notice: notice as u8,
    };
    let (Some(channel), Some(target)) = (net::program(), host.player(player)) else { return };
    if let Err(error) = channel.send(host, target, &update) {
        log::warn(format!("envoi de la grille de programme refusé : {error:?}"));
    }
}

/// Une copie à l'unité de l'objet porté, pour une case de la grille.
pub fn ghost(stack: &ItemStack) -> ItemStack {
    let mut ghost = stack.clone();
    let _ = ghost.set_count(1);
    ghost
}

/// Le programme de la recette de cette grille : ses ingrédients, son produit et ses restes.
fn program(host: &dyn ServerHost, grid: &[Option<ItemStack>], found: &RecipeMatch) -> Option<ProgramRecord> {
    let identity = |stack: &ItemStack| items::identity(host, &ItemResource::of(stack));
    let mut inputs: Vec<(Compound, u128)> = Vec::new();
    for stack in grid.iter().flatten() {
        add(&mut inputs, identity(stack)?, 1);
    }
    let mut outputs: Vec<(Compound, u128)> = vec![(identity(&found.output)?, u128::from(found.output.count()))];
    for rest in found.remainders.iter().flatten() {
        add(&mut outputs, identity(rest)?, u128::from(rest.count()));
    }
    Some(ProgramRecord { kind: ProgramKind::Craft, priority: 0, inputs, outputs })
}

fn add(list: &mut Vec<(Compound, u128)>, identity: Compound, amount: u128) {
    match list.iter_mut().find(|(other, _)| *other == identity) {
        Some((_, total)) => *total += amount,
        None => list.push((identity, amount)),
    }
}

/// Écrit la recette de la grille sur une clé vierge de l'inventaire du joueur : la clé écrite
/// revient dans l'inventaire.
pub fn write(host: &mut dyn ServerHost, player: u128, grid: &[Option<ItemStack>]) -> Notice {
    let Some(found) = recipe(host, grid) else { return Notice::NoRecipe };
    let Some(record) = program(host, grid, &found) else { return Notice::NoRecipe };
    let Some(target) = host.player(player) else { return Notice::None };
    let slots = target.inventory_slots(host).unwrap_or_default();
    let blank = slots.into_iter().find(|(slot, stack)| *slot < 36 && items::is_key(host, stack) && items::key_program(stack).is_none());
    let Some((slot, blank)) = blank else { return Notice::NoBlankKey };
    let Some(written) = items::key_stack(host, Some(&record)) else { return Notice::None };
    let rest = (blank.count() > 1).then(|| {
        let mut rest = blank.clone();
        let _ = rest.set_count(blank.count() - 1);
        rest
    });
    if target.set_inventory_slot(host, slot, rest).is_err() {
        return Notice::None;
    }
    if target.give_stack(host, written).is_err() {
        // Pas de place pour la clé écrite : la vierge reprend sa place.
        let _ = target.set_inventory_slot(host, slot, Some(blank));
        return Notice::InventoryFull;
    }
    Notice::Written
}
