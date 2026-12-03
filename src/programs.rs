//! L'onglet programmes du terminal, côté serveur (spec 7.1) : le brouillon de chaque joueur, ce
//! qu'il fabrique, et l'écriture d'un programme sur une clé USB vierge.
//!
//! Deux modes :
//! - établi : la grille est une grille d'établi fantôme (un clic y copie l'objet porté, à
//!   l'unité, sans le prendre). La recette vient du jeu (`recipe_for` sur `minecraft:crafting`),
//!   avec ses restes (un seau vide après un gâteau), qui deviennent des sous-produits ;
//! - machine : un traitement pour un automate. La grille donne les ingrédients et les trois cases
//!   de droite les résultats, avec leurs quantités (un clic copie la pile portée, un clic droit
//!   ajoute un objet). Une chance en pourcent en fait un craft à probabilité (spec 7.3).

use mod_api::{Compound, Identifier, ItemResource, ItemStack, RecipeInput, RecipeMatch, ServerHost, Tag};
use nexus_engine::{CERTAIN, ProgramKind};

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

/// Les chances qu'on peut choisir, en pourcent, dans l'ordre du bouton.
pub const CHANCES: [u8; 7] = [100, 75, 50, 25, 10, 5, 1];

/// Le brouillon d'un joueur.
#[derive(Clone, Debug)]
pub struct Draft {
    /// Les 9 cases de la grille : les ingrédients.
    pub grid: Vec<Option<ItemStack>>,
    /// Les 3 résultats d'un traitement.
    pub outputs: Vec<Option<ItemStack>>,
    /// Un traitement pour un automate plutôt qu'une recette d'établi.
    pub processing: bool,
    /// La chance d'un traitement, en pourcent.
    pub chance: u8,
    /// Son facteur d'essais max (spec 7.3).
    pub max_tries: u8,
    /// La face de la machine par où entre l'ingrédient de chaque case : 0 pour celle qui touche
    /// l'automate, 1 à 6 pour bas, haut, nord, sud, ouest, est (spec 7.5).
    pub faces: Vec<u8>,
}

impl Default for Draft {
    fn default() -> Self {
        Draft { grid: vec![None; 9], outputs: vec![None; 3], processing: false, chance: 100, max_tries: 3, faces: vec![0; 9] }
    }
}

/// Un clic dans le brouillon : `cell` 0 à 8 pour la grille, 9 à 11 pour les résultats ; `one`
/// pour un clic droit (un objet de plus en mode machine).
pub fn click(draft: &mut Draft, cell: usize, one: bool, carried: Option<&ItemStack>) {
    let processing = draft.processing;
    let slot = match cell {
        0..=8 => &mut draft.grid[cell],
        9..=11 if processing => &mut draft.outputs[cell - 9],
        _ => return,
    };
    let Some(carried) = carried else {
        *slot = None;
        if cell < 9 {
            draft.faces.resize(9, 0);
            draft.faces[cell] = 0;
        }
        return;
    };
    if !processing {
        *slot = Some(ghost(carried, 1));
        return;
    }
    *slot = match slot.take() {
        // Un clic droit sur le même objet en ajoute un.
        Some(current) if one && same_item(&current, carried) => Some(ghost(carried, current.count().saturating_add(1))),
        _ if one => Some(ghost(carried, 1)),
        _ => Some(ghost(carried, carried.count())),
    };
}

fn same_item(a: &ItemStack, b: &ItemStack) -> bool {
    ItemResource::of(a) == ItemResource::of(b)
}

/// Une copie de l'objet porté, à cette quantité, pour une case du brouillon.
fn ghost(stack: &ItemStack, count: u32) -> ItemStack {
    let mut ghost = stack.clone();
    let _ = ghost.set_count(count.max(1));
    ghost
}

/// La lettre de chaque face dans une case : bas, haut, nord, sud, ouest, est.
pub const FACE_LETTERS: [&str; 6] = ["B", "H", "N", "S", "O", "E"];
/// Le nom de chaque face, pour l'infobulle.
pub const FACE_KEYS: [(&str, &str); 6] = [
    ("nexus.program.face.down", "le dessous de la machine"),
    ("nexus.program.face.up", "le dessus de la machine"),
    ("nexus.program.face.north", "sa face nord"),
    ("nexus.program.face.south", "sa face sud"),
    ("nexus.program.face.west", "sa face ouest"),
    ("nexus.program.face.east", "sa face est"),
];

/// La face suivante d'une case d'ingrédient, au maj + clic.
pub fn next_face(draft: &mut Draft, cell: usize) {
    if !draft.processing || cell > 8 || draft.grid[cell].is_none() {
        return;
    }
    draft.faces.resize(9, 0);
    draft.faces[cell] = (draft.faces[cell] + 1) % 7;
}

/// Les facteurs d'essais max qu'on peut choisir, dans l'ordre du bouton (clic droit).
pub const MAX_TRIES: [u8; 4] = [3, 5, 10, 20];

/// Le facteur suivant, au clic droit du bouton de chance.
pub fn next_max_tries(factor: u8) -> u8 {
    let index = MAX_TRIES.iter().position(|&value| value == factor).unwrap_or(0);
    MAX_TRIES[(index + 1) % MAX_TRIES.len()]
}

/// La chance suivante, au bouton.
pub fn next_chance(chance: u8) -> u8 {
    let index = CHANCES.iter().position(|&value| value == chance).unwrap_or(0);
    CHANCES[(index + 1) % CHANCES.len()]
}

/// La recette d'établi de cette grille, si elle en a une.
pub fn recipe(host: &dyn ServerHost, grid: &[Option<ItemStack>]) -> Option<RecipeMatch> {
    let level = host.level(host.dimension())?;
    let crafting = Identifier::parse("minecraft:crafting").ok()?;
    let slots: Vec<Option<ItemStack>> = grid.iter().map(|cell| cell.as_ref().map(|stack| ghost(stack, 1))).collect();
    let input = RecipeInput::Crafting { width: 3, height: 3, slots };
    level.recipe_for(host, &crafting, &input).ok().flatten()
}

/// Envoie au joueur son brouillon et ce qu'il fabrique.
pub fn send(host: &mut dyn ServerHost, player: u128, draft: &Draft, notice: Notice) {
    let outputs: Vec<Option<ItemStack>> = if draft.processing {
        draft.outputs.clone()
    } else {
        vec![recipe(host, &draft.grid).map(|found| found.output), None, None]
    };
    let nbt = |stack: &ItemStack| stack.to_nbt(host).and_then(|nbt| Tag::Compound(nbt).to_network_bytes().ok());
    let update = ProgramUpdate {
        grid: draft.grid.iter().map(|cell| cell.as_ref().and_then(nbt)).collect(),
        outputs: outputs.iter().map(|cell| cell.as_ref().and_then(nbt)).collect(),
        notice: notice as u8,
        processing: draft.processing,
        chance: draft.chance,
        max_tries: draft.max_tries,
        faces: draft.faces.clone(),
    };
    let (Some(channel), Some(target)) = (net::program(), host.player(player)) else { return };
    if let Err(error) = channel.send(host, target, &update) {
        log::warn(format!("envoi de la grille de programme refusé : {error:?}"));
    }
}

fn add(list: &mut Vec<(Compound, u128)>, identity: Compound, amount: u128) {
    match list.iter_mut().find(|(other, _)| *other == identity) {
        Some((_, total)) => *total += amount,
        None => list.push((identity, amount)),
    }
}

/// Le programme du brouillon : la recette d'établi de la grille et ses restes, ou le traitement
/// avec ses quantités et sa chance.
fn program(host: &dyn ServerHost, draft: &Draft) -> Option<ProgramRecord> {
    let identity = |stack: &ItemStack| items::identity(host, &ItemResource::of(stack));
    let mut inputs: Vec<(Compound, u128)> = Vec::new();
    let mut outputs: Vec<(Compound, u128)> = Vec::new();
    if draft.processing {
        let mut faces: Vec<(Compound, u8)> = Vec::new();
        for (cell, stack) in draft.grid.iter().enumerate() {
            let Some(stack) = stack else { continue };
            let identity = identity(stack)?;
            let face = draft.faces.get(cell).copied().unwrap_or(0);
            if face > 0 && !faces.iter().any(|(other, _)| *other == identity) {
                faces.push((identity.clone(), face - 1));
            }
            add(&mut inputs, identity, u128::from(stack.count()));
        }
        for stack in draft.outputs.iter().flatten() {
            add(&mut outputs, identity(stack)?, u128::from(stack.count()));
        }
        if inputs.is_empty() || outputs.is_empty() {
            return None;
        }
        let chance = u32::from(draft.chance.clamp(1, 100)) * (CERTAIN / 100);
        return Some(ProgramRecord {
            kind: ProgramKind::Processing,
            priority: 0,
            inputs,
            outputs,
            chance,
            max_tries: u32::from(draft.max_tries.max(1)),
            faces,
        });
    }
    let found = recipe(host, &draft.grid)?;
    for stack in draft.grid.iter().flatten() {
        add(&mut inputs, identity(stack)?, 1);
    }
    outputs.push((identity(&found.output)?, u128::from(found.output.count())));
    for rest in found.remainders.iter().flatten() {
        add(&mut outputs, identity(rest)?, u128::from(rest.count()));
    }
    Some(ProgramRecord { kind: ProgramKind::Craft, priority: 0, inputs, outputs, chance: CERTAIN, max_tries: 3, faces: Vec::new() })
}

/// Écrit le programme du brouillon sur une clé vierge de l'inventaire du joueur : la clé écrite
/// revient dans l'inventaire.
pub fn write(host: &mut dyn ServerHost, player: u128, draft: &Draft) -> Notice {
    let Some(record) = program(host, draft) else { return Notice::NoRecipe };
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
