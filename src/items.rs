//! Identité durable des objets, et disquettes en tant qu'objets du jeu.

use mod_api::{Compound, Host, Identifier, ItemResource, ItemStack, Tag};
use nexus_engine::{Interner, ResourceKey, Tier};

use crate::persist::{self, MediumRecord};

/// Les types d'objets que le réseau a vus : une clé de session et l'objet sérialisé, qui est
/// son identité durable (objet + composants).
#[derive(Default)]
pub struct ItemTable {
    keys: Interner<Compound>,
    resources: Vec<Option<ItemResource>>,
}

impl ItemTable {
    /// La clé d'un objet dont on a déjà l'identité.
    pub fn key(&mut self, identity: Compound, resource: Option<ItemResource>) -> ResourceKey {
        let key = self.keys.intern(&identity);
        let index = key.0 as usize;
        if index == self.resources.len() {
            self.resources.push(resource);
        } else if self.resources[index].is_none() {
            self.resources[index] = resource;
        }
        key
    }

    /// La clé d'un objet relu d'une sauvegarde. Un objet que le jeu ne reconnaît plus (un mod
    /// retiré) garde sa clé et son identité : il reste stocké et sera réécrit tel quel.
    pub fn key_of_saved(&mut self, host: &dyn Host, identity: Compound) -> ResourceKey {
        if let Some(key) = self.keys.get(&identity) {
            return key;
        }
        let resource = ItemStack::from_nbt(host, &identity).map(|stack| ItemResource::of(&stack));
        self.key(identity, resource)
    }

    pub fn resource(&self, key: ResourceKey) -> Option<&ItemResource> {
        self.resources.get(key.0 as usize)?.as_ref()
    }

    pub fn identity(&self, key: ResourceKey) -> Option<&Compound> {
        self.keys.resolve(key)
    }

    /// Nom lisible : l'identifiant de l'objet (`minecraft:stone`).
    pub fn name(&self, key: ResourceKey) -> String {
        match self.identity(key).and_then(|nbt| nbt.get(&"id".into())) {
            Some(Tag::String(id)) => id.to_string_lossy(),
            _ => format!("objet #{}", key.0),
        }
    }
}

/// L'identité durable d'un objet : sa forme sérialisée, à l'unité.
pub fn identity(host: &dyn Host, resource: &ItemResource) -> Option<Compound> {
    resource.as_stack().to_nbt(host)
}

fn floppy_id(tier: Tier) -> String {
    format!("nexus:floppy_disk_{}", tier.number())
}

/// Le niveau de disquette de cette pile, si c'en est une.
pub fn floppy_tier(host: &dyn Host, stack: &ItemStack) -> Option<Tier> {
    Tier::ALL.into_iter().find(|&tier| {
        Identifier::parse(&floppy_id(tier))
            .ok()
            .and_then(|id| host.item_key(&id))
            .is_some_and(|key| key == stack.item())
    })
}

/// Le contenu enregistré sur une disquette (vide si elle est neuve).
pub fn floppy_contents(stack: &ItemStack) -> Vec<(Compound, u128)> {
    let Some(patch) = stack.components().map(|components| components.as_nbt()) else {
        return Vec::new();
    };
    match patch.get(&"minecraft:custom_data".into()) {
        Some(Tag::Compound(data)) => match data.get(&"nexus_medium".into()) {
            Some(Tag::Compound(medium)) => persist::decode_contents(medium).unwrap_or_default(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Une disquette du jeu qui porte ce contenu.
pub fn floppy_stack(host: &dyn Host, record: &MediumRecord) -> Option<ItemStack> {
    let id = Identifier::parse(&floppy_id(record.tier)).ok()?;
    let mut stack = ItemStack::new(host.item_key(&id)?, 1)?;
    if !record.contents.is_empty() {
        let data: Compound = [("nexus_medium".into(), Tag::Compound(persist::encode_medium(record)))].into();
        let patch: Compound = [("minecraft:custom_data".into(), Tag::Compound(data))].into();
        stack.apply_components(&patch).ok()?;
    }
    Some(stack)
}
