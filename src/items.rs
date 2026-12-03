//! Identité durable des objets, et supports (disquettes, CD…) en tant qu'objets du jeu.

use mod_api::{Compound, Host, Identifier, ItemResource, ItemStack, Tag};
use nexus_engine::{Cooler, Interner, MediumFamily, Part, Processor, RamStick, ResourceKey, ServerKind, Tier};

use crate::persist::{self, DropRecord, MediumRecord, ProgramRecord};

/// Les types d'objets que le réseau a vus : une clé de session et l'objet sérialisé, qui est
/// son identité durable (objet + composants).
#[derive(Default)]
pub struct ItemTable {
    keys: Interner<Compound>,
    resources: Vec<Option<ItemResource>>,
}

impl ItemTable {
    /// Le nombre de types connus : leurs clés vont de 0 à `len() - 1`.
    pub fn len(&self) -> usize {
        self.resources.len()
    }

    /// La clé d'un objet déjà vu, sans en créer : pour un autre niveau qui ne l'a peut-être
    /// jamais vu.
    pub fn find(&self, identity: &Compound) -> Option<ResourceKey> {
        self.keys.get(identity)
    }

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

    /// Nom lisible : l'identifiant de l'objet (`minecraft:stone`), suivi de son nom personnalisé
    /// (`minecraft:diamond « Test 00012 »`) ou d'une marque s'il a d'autres composants : deux
    /// lignes au même identifiant sont alors deux types différents.
    pub fn name(&self, key: ResourceKey) -> String {
        let Some(nbt) = self.identity(key) else { return format!("objet #{}", key.0) };
        let id = match nbt.get(&"id".into()) {
            Some(Tag::String(id)) => id.to_string_lossy(),
            _ => format!("objet #{}", key.0),
        };
        let Some(Tag::Compound(components)) = nbt.get(&"components".into()) else { return id };
        if components.is_empty() {
            return id;
        }
        match components.get(&"minecraft:custom_name".into()).and_then(plain_text) {
            Some(name) => format!("{id} « {name} »"),
            None => format!("{id} (+ composants)"),
        }
    }
}

/// Le texte d'un composant de texte simple : une chaîne, ou `{text: "…"}`.
fn plain_text(tag: &Tag) -> Option<String> {
    match tag {
        Tag::String(text) => Some(text.to_string_lossy()),
        Tag::Compound(text) => match text.get(&"text".into()) {
            Some(Tag::String(text)) => Some(text.to_string_lossy()),
            _ => None,
        },
        _ => None,
    }
}

/// L'identité durable d'un objet : sa forme sérialisée, à l'unité.
pub fn identity(host: &dyn Host, resource: &ItemResource) -> Option<Compound> {
    resource.as_stack().to_nbt(host)
}

/// L'identifiant de l'objet d'un support : `nexus:floppy_disk_1`, `nexus:cd_2`…
fn medium_id(family: MediumFamily, tier: Tier) -> String {
    let name = match family {
        MediumFamily::Floppy => "floppy_disk",
        MediumFamily::Cd => "cd",
        MediumFamily::HardDrive => "hard_drive",
        MediumFamily::Ssd => "ssd",
    };
    format!("nexus:{name}_{}", tier.number())
}

/// La famille et le niveau du support que cette pile représente, si c'en est un.
pub fn medium_kind(host: &dyn Host, stack: &ItemStack) -> Option<(MediumFamily, Tier)> {
    MediumFamily::ALL
        .into_iter()
        .flat_map(|family| Tier::ALL.into_iter().map(move |tier| (family, tier)))
        .find(|&(family, tier)| {
            Identifier::parse(&medium_id(family, tier))
                .ok()
                .and_then(|id| host.item_key(&id))
                .is_some_and(|key| key == stack.item())
        })
}

/// Le contenu enregistré sur un support (vide s'il est neuf).
pub fn medium_contents(stack: &ItemStack) -> Vec<(Compound, u128)> {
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

/// L'objet du jeu qui porte ce support et son contenu.
pub fn medium_stack(host: &dyn Host, record: &MediumRecord) -> Option<ItemStack> {
    let id = Identifier::parse(&medium_id(record.family, record.tier)).ok()?;
    let mut stack = ItemStack::new(host.item_key(&id)?, 1)?;
    if !record.contents.is_empty() {
        let data: Compound = [("nexus_medium".into(), Tag::Compound(persist::encode_medium(record)))].into();
        let patch: Compound = [("minecraft:custom_data".into(), Tag::Compound(data))].into();
        stack.apply_components(&patch).ok()?;
    }
    Some(stack)
}

fn server_id(kind: ServerKind) -> &'static str {
    match kind {
        ServerKind::Storage => "nexus:storage_server",
        ServerKind::AdvancedStorage => "nexus:advanced_storage_server",
        ServerKind::Compute => "nexus:compute_server",
        ServerKind::Ups(Tier::One) => "nexus:ups_module_1",
        ServerKind::Ups(_) => "nexus:ups_module_2",
        ServerKind::Network => "nexus:network_server",
    }
}

/// La pile d'un objet par son identifiant (`nexus:usb_key`).
fn stack_of(host: &dyn Host, id: &str) -> Option<ItemStack> {
    ItemStack::new(host.item_key(&Identifier::parse(id).ok()?)?, 1)
}

/// Ajoute `data` sous `name` dans les données personnalisées de la pile.
pub(crate) fn with_data(mut stack: ItemStack, name: &str, data: Tag) -> Option<ItemStack> {
    let data: Compound = [(name.into(), data)].into();
    let patch: Compound = [("minecraft:custom_data".into(), Tag::Compound(data))].into();
    stack.apply_components(&patch).ok()?;
    Some(stack)
}

/// Les données personnalisées `name` d'une pile.
pub(crate) fn data_of(stack: &ItemStack, name: &str) -> Option<Tag> {
    let patch = stack.components()?.as_nbt();
    let Some(Tag::Compound(data)) = patch.get(&"minecraft:custom_data".into()) else { return None };
    data.get(&name.into()).cloned()
}

/// Les pièces d'un serveur de calcul (vide pour un serveur neuf).
pub fn server_parts(stack: &ItemStack) -> Vec<Option<Part>> {
    data_of(stack, "nexus_parts").and_then(|tag| persist::decode_parts(&tag).ok()).unwrap_or_default()
}

/// L'objet du jeu d'une clé USB, avec son programme ou vierge.
pub fn key_stack(host: &dyn Host, program: Option<&ProgramRecord>) -> Option<ItemStack> {
    let stack = stack_of(host, "nexus:usb_key")?;
    match program {
        Some(program) => with_data(stack, "nexus_program", Tag::Compound(persist::encode_program(program))),
        None => Some(stack),
    }
}

/// Le programme d'une clé USB, s'il y en a un.
pub fn key_program(stack: &ItemStack) -> Option<ProgramRecord> {
    match data_of(stack, "nexus_program")? {
        Tag::Compound(program) => persist::decode_program(&program).ok(),
        _ => None,
    }
}

/// Cette pile est-elle une clé USB (vierge ou écrite) ?
pub fn is_key(host: &dyn Host, stack: &ItemStack) -> bool {
    is_item(host, stack, "nexus:usb_key")
}

pub(crate) fn is_item(host: &dyn Host, stack: &ItemStack, id: &str) -> bool {
    Identifier::parse(id).ok().and_then(|id| host.item_key(&id)).is_some_and(|key| key == stack.item())
}

/// L'objet d'une pièce de serveur de calcul.
pub fn part_id(part: Part) -> &'static str {
    match part {
        Part::Processor(Processor::Basic) => "nexus:processor_basic",
        Part::Processor(Processor::Standard) => "nexus:processor_standard",
        Part::Processor(Processor::Advanced) => "nexus:processor_advanced",
        Part::Processor(Processor::Pro) => "nexus:processor_pro",
        Part::Processor(Processor::Server) => "nexus:processor_server",
        Part::Processor(Processor::Endgame) => "nexus:processor_endgame",
        Part::Ram(RamStick::Mb512) => "nexus:ram_512mb",
        Part::Ram(RamStick::Gb2) => "nexus:ram_2gb",
        Part::Ram(RamStick::Gb8) => "nexus:ram_8gb",
        Part::Ram(RamStick::Gb32) => "nexus:ram_32gb",
    }
}

const PARTS: [Part; 10] = [
    Part::Processor(Processor::Basic),
    Part::Processor(Processor::Standard),
    Part::Processor(Processor::Advanced),
    Part::Processor(Processor::Pro),
    Part::Processor(Processor::Server),
    Part::Processor(Processor::Endgame),
    Part::Ram(RamStick::Mb512),
    Part::Ram(RamStick::Gb2),
    Part::Ram(RamStick::Gb8),
    Part::Ram(RamStick::Gb32),
];

/// La pièce que cette pile représente, si c'en est une.
pub fn part_kind(host: &dyn Host, stack: &ItemStack) -> Option<Part> {
    PARTS.into_iter().find(|&part| is_item(host, stack, part_id(part)))
}

pub fn part_stack(host: &dyn Host, part: Part) -> Option<ItemStack> {
    stack_of(host, part_id(part))
}

/// L'objet d'un module d'échangeur.
pub fn cooler_id(cooler: Cooler) -> &'static str {
    match cooler {
        Cooler::Fan => "nexus:fan",
        Cooler::Radiator => "nexus:radiator",
        Cooler::CpuCooler => "nexus:cpu_cooler",
        Cooler::Pump => "nexus:pump",
        Cooler::Watercooling => "nexus:watercooling",
    }
}

/// Le module d'échangeur que porte cette pile.
pub fn cooler_kind(host: &dyn Host, stack: &ItemStack) -> Option<Cooler> {
    Cooler::ALL.into_iter().find(|&cooler| is_item(host, stack, cooler_id(cooler)))
}

/// Une pile d'objets d'une identité durable : au plus une pile pleine.
pub fn items_stack(host: &dyn Host, identity: &Compound, count: u128) -> Option<ItemStack> {
    let mut stack = ItemStack::from_nbt(host, identity)?;
    let max = host.max_stack_size(stack.item()).unwrap_or(64).max(1);
    stack.set_count(u32::try_from(count).unwrap_or(u32::MAX).min(max)).ok()?;
    Some(stack)
}

/// Le serveur que cette pile représente, si c'en est un.
pub fn server_kind(host: &dyn Host, stack: &ItemStack) -> Option<ServerKind> {
    ServerKind::ALL.into_iter().find(|&kind| {
        Identifier::parse(server_id(kind)).ok().and_then(|id| host.item_key(&id)).is_some_and(|key| key == stack.item())
    })
}

/// Les supports qu'un serveur porte, à leur place (vide pour un serveur neuf).
pub fn server_media(stack: &ItemStack) -> Vec<Option<MediumRecord>> {
    let Some(patch) = stack.components().map(|components| components.as_nbt()) else {
        return Vec::new();
    };
    let Some(Tag::Compound(data)) = patch.get(&"minecraft:custom_data".into()) else { return Vec::new() };
    data.get(&"nexus_server".into()).and_then(|media| persist::decode_server_media(media).ok()).unwrap_or_default()
}

/// L'objet du jeu d'un serveur qui porte ces supports, ou ces pièces pour un serveur de calcul.
pub fn server_stack(host: &dyn Host, kind: ServerKind, media: &[Option<MediumRecord>], parts: &[Option<Part>]) -> Option<ItemStack> {
    let mut stack = stack_of(host, server_id(kind))?;
    if media.iter().any(Option::is_some) {
        stack = with_data(stack, "nexus_server", persist::encode_server_media(media))?;
    }
    if parts.iter().any(Option::is_some) {
        stack = with_data(stack, "nexus_parts", persist::encode_parts(parts))?;
    }
    Some(stack)
}

/// L'objet du jeu de ce qu'un appareil cassé rend. Pour des objets en vrac, une pile au plus :
/// l'appelant fait tomber le reste ensuite.
pub fn drop_stack(host: &dyn Host, record: &DropRecord) -> Option<ItemStack> {
    match record {
        DropRecord::Medium(record) => medium_stack(host, record),
        DropRecord::Server(kind, media, parts) => server_stack(host, *kind, media, parts),
        DropRecord::Key(program) => key_stack(host, program.as_ref()),
        DropRecord::Part(part) => part_stack(host, *part),
        DropRecord::Items(identity, count) => items_stack(host, identity, *count),
    }
}
