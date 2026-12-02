//! Sauvegarde de l'état d'un niveau dans un Attachment de niveau.
//!
//! Les objets y sont écrits par leur identité durable (le NBT de l'objet), jamais par la clé de
//! session du moteur. Le codec ne voit pas le jeu : la traduction clé ↔ identité se fait avant,
//! avec l'[`ItemTable`].

use mod_api::{AttachmentCodec, AttachmentError, AttachmentType, Compound, Host, Tag};
use nexus_engine::{
    CableKind, DeviceId, DeviceKind, EngineState, FilterRule, MatchMode, Medium, MediumFamily, NetworkId, OrderId,
    Part, PortFilter, Pos, Processor, Program, ProgramKind, RamStick, ResourceKey, SavedDevice, SavedMedium,
    SavedOrder, SavedPort, ServerKind, Side, Tier,
};

use crate::items::ItemTable;

/// Tout ce que Nexus garde pour un niveau.
pub static LEVEL: AttachmentType<SavedLevel> = AttachmentType {
    namespace: "nexus",
    name: "level",
    default: SavedLevel::default,
    codec: Some(AttachmentCodec { encode: encode_level, decode: decode_level }),
    copy_on_death: false,
    sync: false,
};

#[derive(Clone, Debug, Default)]
pub struct SavedLevel {
    pub cables: Vec<(Pos, CableKind)>,
    pub devices: Vec<DeviceRecord>,
    pub next_device: u64,
    pub next_network: u64,
    /// Supports et serveurs sortis d'un appareil cassé, pas encore tombés au sol.
    pub drops: Vec<(Pos, DropRecord)>,
    /// Les commandes de l'autocraft (depuis la version 5).
    pub orders: Vec<OrderRecord>,
}

/// Ce qui attend de tomber au sol : un support, un serveur avec ses supports ou ses pièces, une
/// clé USB, ou des objets qu'une commande gardait.
#[derive(Clone, Debug)]
pub enum DropRecord {
    Medium(MediumRecord),
    Server(ServerKind, Vec<Option<MediumRecord>>, Vec<Option<Part>>),
    /// Une clé USB, avec son programme ou vierge.
    Key(Option<ProgramRecord>),
    /// Une pièce de serveur de calcul.
    Part(Part),
    Items(Compound, u128),
}

/// Ce qu'un appareil cassé rend, côté moteur.
#[derive(Clone, Debug)]
pub enum Drop {
    Medium(Medium),
    Server(ServerKind, Vec<Option<Medium>>, Vec<Option<Part>>),
    Key(Option<Program>),
    Part(Part),
    Items(ResourceKey, u128),
}

impl DropRecord {
    pub fn of(drop: &Drop, items: &ItemTable) -> Self {
        match drop {
            Drop::Medium(medium) => DropRecord::Medium(MediumRecord::of(medium, items)),
            Drop::Server(kind, media, parts) => DropRecord::Server(
                *kind,
                media.iter().map(|medium| medium.as_ref().map(|medium| MediumRecord::of(medium, items))).collect(),
                parts.clone(),
            ),
            Drop::Key(program) => DropRecord::Key(program.as_ref().map(|program| ProgramRecord::of(program, items))),
            Drop::Part(part) => DropRecord::Part(*part),
            Drop::Items(key, amount) => DropRecord::Items(identity(items, *key), *amount),
        }
    }

    pub fn restore(self, host: &dyn Host, items: &mut ItemTable) -> Drop {
        match self {
            DropRecord::Medium(record) => Drop::Medium(record.restore(host, items)),
            DropRecord::Server(kind, media, parts) => Drop::Server(
                kind,
                media.into_iter().map(|record| record.map(|record| record.restore(host, items))).collect(),
                parts,
            ),
            // Un programme illisible (sans entrée ni sortie) : sa clé revient vierge.
            DropRecord::Key(record) => Drop::Key(record.and_then(|record| record.restore(host, items))),
            DropRecord::Part(part) => Drop::Part(part),
            DropRecord::Items(identity, amount) => Drop::Items(items.key_of_saved(host, identity), amount),
        }
    }
}

fn identity(items: &ItemTable, key: ResourceKey) -> Compound {
    items.identity(key).cloned().expect("toute clé du moteur vient de la table")
}

fn identities(items: &ItemTable, list: &[(ResourceKey, u128)]) -> Vec<(Compound, u128)> {
    list.iter().map(|&(key, amount)| (identity(items, key), amount)).collect()
}

fn keys(host: &dyn Host, items: &mut ItemTable, list: Vec<(Compound, u128)>) -> Vec<(ResourceKey, u128)> {
    list.into_iter().map(|(identity, amount)| (items.key_of_saved(host, identity), amount)).collect()
}

/// Un programme, ses objets par leur identité.
#[derive(Clone, Debug)]
pub struct ProgramRecord {
    pub kind: ProgramKind,
    pub priority: i32,
    pub inputs: Vec<(Compound, u128)>,
    pub outputs: Vec<(Compound, u128)>,
}

impl ProgramRecord {
    pub fn of(program: &Program, items: &ItemTable) -> Self {
        ProgramRecord {
            kind: program.kind(),
            priority: program.priority(),
            inputs: identities(items, program.inputs()),
            outputs: identities(items, program.outputs()),
        }
    }

    pub fn restore(self, host: &dyn Host, items: &mut ItemTable) -> Option<Program> {
        let inputs = keys(host, items, self.inputs);
        let outputs = keys(host, items, self.outputs);
        Program::new(self.kind, inputs, outputs).map(|program| program.with_priority(self.priority))
    }
}

/// Une commande, ses objets par leur identité.
#[derive(Clone, Debug)]
pub struct OrderRecord {
    pub id: u64,
    pub target: (Compound, u128),
    pub rack: u64,
    pub server: usize,
    pub ram: u128,
    pub held: Vec<(Compound, u128)>,
    pub steps: Vec<(ProgramRecord, u128)>,
    pub cancelled: bool,
}

#[derive(Clone, Debug)]
pub struct DeviceRecord {
    pub id: u64,
    pub pos: Pos,
    pub kind: DeviceKind,
    pub priority: i32,
    pub energy: u64,
    pub network: Option<u64>,
    pub slots: Vec<Option<MediumRecord>>,
    pub servers: Vec<Option<ServerKind>>,
    pub port: Option<PortRecord>,
    /// Les pièces des serveurs de calcul d'une baie.
    pub parts: Vec<Option<Part>>,
    /// Les programmes des clés d'un fabricateur.
    pub programs: Vec<Option<ProgramRecord>>,
}

/// Le côté et le filtre d'un port, ses objets par leur identité.
#[derive(Clone, Debug)]
pub struct PortRecord {
    pub face: Side,
    pub whitelist: bool,
    pub cells: Vec<Option<(Compound, MatchMode)>>,
}

impl PortRecord {
    fn of(port: &SavedPort, items: &ItemTable) -> Self {
        let cells = port
            .filter
            .cells()
            .iter()
            .map(|cell| {
                let rule = cell.as_ref()?;
                Some((items.identity(rule.key).cloned().expect("toute clé du moteur vient de la table"), rule.mode.clone()))
            })
            .collect();
        PortRecord { face: port.face, whitelist: port.filter.whitelist, cells }
    }

    fn restore(self, host: &dyn Host, items: &mut ItemTable) -> SavedPort {
        let cells: Vec<Option<FilterRule>> = self
            .cells
            .into_iter()
            .map(|cell| cell.map(|(identity, mode)| FilterRule { key: items.key_of_saved(host, identity), mode }))
            .collect();
        SavedPort { face: self.face, filter: PortFilter::new(self.whitelist, cells) }
    }
}

#[derive(Clone, Debug)]
pub struct MediumRecord {
    pub family: MediumFamily,
    pub tier: Tier,
    pub contents: Vec<(Compound, u128)>,
}

impl MediumRecord {
    pub fn of(medium: &Medium, items: &ItemTable) -> Self {
        let contents = medium
            .contents()
            .map(|(key, amount)| {
                let identity = items.identity(key).cloned().expect("toute clé du moteur vient de la table");
                (identity, amount)
            })
            .collect();
        MediumRecord { family: medium.family(), tier: medium.tier(), contents }
    }

    pub fn restore(self, host: &dyn Host, items: &mut ItemTable) -> Medium {
        let contents: Vec<_> =
            self.contents.into_iter().map(|(identity, amount)| (items.key_of_saved(host, identity), amount)).collect();
        Medium::with_contents(self.family, self.tier, contents)
    }
}

impl SavedLevel {
    pub fn of(state: &EngineState, drops: &[(Pos, Drop)], items: &ItemTable) -> Self {
        let record = |saved: &SavedMedium| MediumRecord::of(&saved.restore(), items);
        SavedLevel {
            cables: state.cables.clone(),
            devices: state
                .devices
                .iter()
                .map(|device| DeviceRecord {
                    id: device.id.0,
                    pos: device.pos,
                    kind: device.kind,
                    priority: device.priority,
                    energy: device.energy,
                    network: device.network_id.map(|id| id.0),
                    slots: device.slots.iter().map(|slot| slot.as_ref().map(record)).collect(),
                    servers: device.servers.clone(),
                    port: device.port.as_ref().map(|port| PortRecord::of(port, items)),
                    parts: device.parts.clone(),
                    programs: device.programs.iter().map(|program| program.as_ref().map(|p| ProgramRecord::of(p, items))).collect(),
                })
                .collect(),
            next_device: state.next_device,
            next_network: state.next_network,
            drops: drops.iter().map(|(pos, drop)| (*pos, DropRecord::of(drop, items))).collect(),
            orders: state
                .orders
                .iter()
                .map(|order| OrderRecord {
                    id: order.id.0,
                    target: (identity(items, order.target.0), order.target.1),
                    rack: order.rack.0,
                    server: order.server,
                    ram: order.ram,
                    held: identities(items, &order.held),
                    steps: order.steps.iter().map(|(program, waiting)| (ProgramRecord::of(program, items), *waiting)).collect(),
                    cancelled: order.cancelled,
                })
                .collect(),
        }
    }

    pub fn restore(self, host: &dyn Host, items: &mut ItemTable) -> (EngineState, Vec<(Pos, Drop)>) {
        let devices = self
            .devices
            .into_iter()
            .map(|device| SavedDevice {
                id: DeviceId(device.id),
                pos: device.pos,
                kind: device.kind,
                priority: device.priority,
                energy: device.energy,
                network_id: device.network.map(NetworkId),
                slots: device
                    .slots
                    .into_iter()
                    .map(|slot| slot.map(|record| SavedMedium::of(&record.restore(host, items))))
                    .collect(),
                servers: device.servers,
                port: device.port.map(|port| port.restore(host, items)),
                parts: device.parts,
                programs: device.programs.into_iter().map(|record| record.and_then(|record| record.restore(host, items))).collect(),
            })
            .collect();
        let orders = self
            .orders
            .into_iter()
            .map(|order| SavedOrder {
                id: OrderId(order.id),
                target: (items.key_of_saved(host, order.target.0), order.target.1),
                rack: DeviceId(order.rack),
                server: order.server,
                ram: order.ram,
                held: keys(host, items, order.held),
                // Un programme illisible ne peut plus tourner : ses ingrédients restent dans la
                // RAM et reviennent au réseau à la livraison.
                steps: order.steps.into_iter().filter_map(|(record, waiting)| Some((record.restore(host, items)?, waiting))).collect(),
                cancelled: order.cancelled,
            })
            .collect();
        let state = EngineState {
            cables: self.cables,
            devices,
            next_device: self.next_device,
            next_network: self.next_network,
            orders,
        };
        let drops = self.drops.into_iter().map(|(pos, record)| (pos, record.restore(host, items))).collect();
        (state, drops)
    }
}

// --- Codec ---------------------------------------------------------------------------------------

fn pos_tag(pos: Pos) -> Tag {
    Tag::IntArray(vec![pos.x, pos.y, pos.z])
}

fn tag_pos(tag: &Tag) -> Result<Pos, AttachmentError> {
    match tag {
        Tag::IntArray(v) if v.len() == 3 => Ok(Pos::new(v[0], v[1], v[2])),
        _ => Err(AttachmentError::Decode),
    }
}

fn u128_tag(value: u128) -> Tag {
    Tag::LongArray(vec![(value >> 64) as u64 as i64, value as u64 as i64])
}

fn tag_u128(tag: &Tag) -> Result<u128, AttachmentError> {
    match tag {
        Tag::LongArray(v) if v.len() == 2 => Ok((u128::from(v[0] as u64) << 64) | u128::from(v[1] as u64)),
        _ => Err(AttachmentError::Decode),
    }
}

fn get<'a>(compound: &'a Compound, key: &str) -> Result<&'a Tag, AttachmentError> {
    compound.get(&key.into()).ok_or(AttachmentError::Decode)
}

fn long(compound: &Compound, key: &str) -> Result<i64, AttachmentError> {
    match get(compound, key)? {
        Tag::Long(v) => Ok(*v),
        _ => Err(AttachmentError::Decode),
    }
}

fn int(compound: &Compound, key: &str) -> Result<i32, AttachmentError> {
    match get(compound, key)? {
        Tag::Int(v) => Ok(*v),
        _ => Err(AttachmentError::Decode),
    }
}

fn list<'a>(compound: &'a Compound, key: &str) -> Result<&'a [Tag], AttachmentError> {
    match compound.get(&key.into()) {
        Some(Tag::List(items)) => Ok(items),
        None => Ok(&[]),
        _ => Err(AttachmentError::Decode),
    }
}

fn compound_of(tag: &Tag) -> Result<&Compound, AttachmentError> {
    match tag {
        Tag::Compound(c) => Ok(c),
        _ => Err(AttachmentError::Decode),
    }
}

fn tier_of(number: i32) -> Result<Tier, AttachmentError> {
    u8::try_from(number).ok().and_then(Tier::from_number).ok_or(AttachmentError::Decode)
}

fn kind_code(kind: DeviceKind) -> i32 {
    match kind {
        DeviceKind::DesktopDrive => 0,
        DeviceKind::Pc => 1,
        DeviceKind::Rack => 2,
        DeviceKind::LargeRack => 3,
        DeviceKind::CreativeUps => 4,
        DeviceKind::ImportPort(tier) => 10 + i32::from(tier.number()),
        DeviceKind::ExportPort(tier) => 20 + i32::from(tier.number()),
        DeviceKind::Switch(tier) => 30 + i32::from(tier.number()),
        DeviceKind::Fabricator(tier) => 40 + i32::from(tier.number()),
    }
}

fn kind_of(code: i32) -> Result<DeviceKind, AttachmentError> {
    match code {
        0 => Ok(DeviceKind::DesktopDrive),
        1 => Ok(DeviceKind::Pc),
        2 => Ok(DeviceKind::Rack),
        3 => Ok(DeviceKind::LargeRack),
        4 => Ok(DeviceKind::CreativeUps),
        11..=13 => Ok(DeviceKind::ImportPort(tier_of(code - 10)?)),
        21..=23 => Ok(DeviceKind::ExportPort(tier_of(code - 20)?)),
        31..=33 => Ok(DeviceKind::Switch(tier_of(code - 30)?)),
        41..=43 => Ok(DeviceKind::Fabricator(tier_of(code - 40)?)),
        _ => Err(AttachmentError::Decode),
    }
}

/// Un câble : sa position, son niveau et, depuis la version 4, sa sorte (0 cuivre, absente dans
/// les anciennes sauvegardes ; 1 fibre ; 2 faisceau, avec le côté de son bloc précédent).
fn encode_cable(pos: Pos, kind: CableKind) -> Compound {
    let mut entry: Compound = [("pos".into(), pos_tag(pos))].into();
    match kind {
        CableKind::Copper(tier) => {
            entry.insert("tier".into(), Tag::Int(i32::from(tier.number())));
        }
        CableKind::Fiber(tier) => {
            entry.insert("kind".into(), Tag::Int(1));
            entry.insert("tier".into(), Tag::Int(i32::from(tier.number())));
        }
        CableKind::Bundle(from) => {
            entry.insert("kind".into(), Tag::Int(2));
            entry.insert("from".into(), Tag::Int(from.index() as i32));
        }
    }
    entry
}

fn decode_cable(entry: &Compound) -> Result<(Pos, CableKind), AttachmentError> {
    let pos = tag_pos(get(entry, "pos")?)?;
    let kind = match entry.get(&"kind".into()).map(|_| int(entry, "kind")).transpose()? {
        None | Some(0) => CableKind::Copper(tier_of(int(entry, "tier")?)?),
        Some(1) => CableKind::Fiber(tier_of(int(entry, "tier")?)?),
        Some(2) => {
            let from = usize::try_from(int(entry, "from")?).ok().and_then(|i| Side::ALL.get(i).copied());
            CableKind::Bundle(from.ok_or(AttachmentError::Decode)?)
        }
        Some(_) => return Err(AttachmentError::Decode),
    };
    Ok((pos, kind))
}

fn mode_code(mode: &MatchMode) -> (i32, String) {
    match mode {
        MatchMode::Exact => (0, String::new()),
        MatchMode::Mod => (1, String::new()),
        MatchMode::Tag(tag) => (2, tag.clone()),
    }
}

fn encode_port(port: &PortRecord) -> Compound {
    let cells = port
        .cells
        .iter()
        .map(|cell| {
            let Some((identity, mode)) = cell else { return Tag::Compound(Compound::new()) };
            let (code, tag) = mode_code(mode);
            let mut entry: Compound = [("item".into(), Tag::Compound(identity.clone())), ("mode".into(), Tag::Int(code))].into();
            if code == 2 {
                entry.insert("tag".into(), Tag::String(tag.as_str().into()));
            }
            Tag::Compound(entry)
        })
        .collect();
    [
        ("face".into(), Tag::Int(port.face.index() as i32)),
        ("whitelist".into(), Tag::Byte(i8::from(port.whitelist))),
        ("cells".into(), Tag::List(cells)),
    ]
    .into()
}

fn decode_port(compound: &Compound) -> Result<PortRecord, AttachmentError> {
    let face = usize::try_from(int(compound, "face")?).ok().and_then(|i| Side::ALL.get(i).copied()).ok_or(AttachmentError::Decode)?;
    let whitelist = matches!(compound.get(&"whitelist".into()), Some(Tag::Byte(1)));
    let cells = list(compound, "cells")?
        .iter()
        .map(|cell| {
            let cell = compound_of(cell)?;
            if cell.is_empty() {
                return Ok(None);
            }
            let identity = compound_of(get(cell, "item")?)?.clone();
            let mode = match int(cell, "mode")? {
                0 => MatchMode::Exact,
                1 => MatchMode::Mod,
                2 => match get(cell, "tag")? {
                    Tag::String(tag) => MatchMode::Tag(tag.to_string_lossy()),
                    _ => return Err(AttachmentError::Decode),
                },
                _ => return Err(AttachmentError::Decode),
            };
            Ok(Some((identity, mode)))
        })
        .collect::<Result<_, _>>()?;
    Ok(PortRecord { face, whitelist, cells })
}

pub fn encode_medium(record: &MediumRecord) -> Compound {
    let items = record
        .contents
        .iter()
        .map(|(identity, amount)| {
            Tag::Compound([("item".into(), Tag::Compound(identity.clone())), ("count".into(), u128_tag(*amount))].into())
        })
        .collect();
    [
        ("family".into(), Tag::Int(record.family.index() as i32)),
        ("tier".into(), Tag::Int(i32::from(record.tier.number()))),
        ("items".into(), Tag::List(items)),
    ]
    .into()
}

pub fn decode_contents(compound: &Compound) -> Result<Vec<(Compound, u128)>, AttachmentError> {
    list(compound, "items")?
        .iter()
        .map(|entry| {
            let entry = compound_of(entry)?;
            Ok((compound_of(get(entry, "item")?)?.clone(), tag_u128(get(entry, "count")?)?))
        })
        .collect()
}

/// Code d'un serveur : 0 = serveur de stockage, 1 = avancé, 2 = calcul.
pub fn server_code(kind: ServerKind) -> i32 {
    match kind {
        ServerKind::Storage => 0,
        ServerKind::AdvancedStorage => 1,
        ServerKind::Compute => 2,
    }
}

pub fn server_of(code: i32) -> Option<ServerKind> {
    match code {
        0 => Some(ServerKind::Storage),
        1 => Some(ServerKind::AdvancedStorage),
        2 => Some(ServerKind::Compute),
        _ => None,
    }
}

/// Code d'une pièce : 100 + rang du processeur, 200 + rang de la barrette ; -1 pour une place
/// libre.
pub fn part_code(part: Option<Part>) -> i32 {
    match part {
        None => -1,
        Some(Part::Processor(processor)) => 100 + processor.index() as i32,
        Some(Part::Ram(stick)) => 200 + stick.index() as i32,
    }
}

pub fn part_of(code: i32) -> Result<Option<Part>, AttachmentError> {
    let index = |base: i32| usize::try_from(code - base).ok();
    match code {
        -1 => Ok(None),
        100..=199 => index(100).and_then(|i| Processor::ALL.get(i)).map(|&p| Some(Part::Processor(p))).ok_or(AttachmentError::Decode),
        200..=299 => index(200).and_then(|i| RamStick::ALL.get(i)).map(|&r| Some(Part::Ram(r))).ok_or(AttachmentError::Decode),
        _ => Err(AttachmentError::Decode),
    }
}

pub fn encode_parts(parts: &[Option<Part>]) -> Tag {
    Tag::IntArray(parts.iter().map(|&part| part_code(part)).collect())
}

pub fn decode_parts(tag: &Tag) -> Result<Vec<Option<Part>>, AttachmentError> {
    match tag {
        Tag::IntArray(codes) => codes.iter().map(|&code| part_of(code)).collect(),
        _ => Err(AttachmentError::Decode),
    }
}

fn encode_amounts(list: &[(Compound, u128)]) -> Tag {
    Tag::List(
        list.iter()
            .map(|(identity, amount)| Tag::Compound([("item".into(), Tag::Compound(identity.clone())), ("count".into(), u128_tag(*amount))].into()))
            .collect(),
    )
}

fn decode_amounts(compound: &Compound, key: &str) -> Result<Vec<(Compound, u128)>, AttachmentError> {
    list(compound, key)?
        .iter()
        .map(|entry| {
            let entry = compound_of(entry)?;
            Ok((compound_of(get(entry, "item")?)?.clone(), tag_u128(get(entry, "count")?)?))
        })
        .collect()
}

/// Un programme : sa sorte (0 craft, 1 traitement), sa priorité, ses entrées et ses sorties.
pub fn encode_program(program: &ProgramRecord) -> Compound {
    let kind = match program.kind {
        ProgramKind::Craft => 0,
        ProgramKind::Processing => 1,
    };
    [
        ("kind".into(), Tag::Int(kind)),
        ("priority".into(), Tag::Int(program.priority)),
        ("inputs".into(), encode_amounts(&program.inputs)),
        ("outputs".into(), encode_amounts(&program.outputs)),
    ]
    .into()
}

pub fn decode_program(compound: &Compound) -> Result<ProgramRecord, AttachmentError> {
    let kind = match int(compound, "kind")? {
        0 => ProgramKind::Craft,
        1 => ProgramKind::Processing,
        _ => return Err(AttachmentError::Decode),
    };
    Ok(ProgramRecord {
        kind,
        priority: int(compound, "priority")?,
        inputs: decode_amounts(compound, "inputs")?,
        outputs: decode_amounts(compound, "outputs")?,
    })
}

fn encode_order(order: &OrderRecord) -> Compound {
    let steps = order
        .steps
        .iter()
        .map(|(program, waiting)| Tag::Compound([("program".into(), Tag::Compound(encode_program(program))), ("waiting".into(), u128_tag(*waiting))].into()))
        .collect();
    [
        ("id".into(), Tag::Long(order.id as i64)),
        ("item".into(), Tag::Compound(order.target.0.clone())),
        ("count".into(), u128_tag(order.target.1)),
        ("rack".into(), Tag::Long(order.rack as i64)),
        ("server".into(), Tag::Int(order.server as i32)),
        ("ram".into(), u128_tag(order.ram)),
        ("held".into(), encode_amounts(&order.held)),
        ("steps".into(), Tag::List(steps)),
        ("cancelled".into(), Tag::Byte(i8::from(order.cancelled))),
    ]
    .into()
}

fn decode_order(compound: &Compound) -> Result<OrderRecord, AttachmentError> {
    let steps = list(compound, "steps")?
        .iter()
        .map(|step| {
            let step = compound_of(step)?;
            Ok((decode_program(compound_of(get(step, "program")?)?)?, tag_u128(get(step, "waiting")?)?))
        })
        .collect::<Result<_, _>>()?;
    Ok(OrderRecord {
        id: long(compound, "id")? as u64,
        target: (compound_of(get(compound, "item")?)?.clone(), tag_u128(get(compound, "count")?)?),
        rack: long(compound, "rack")? as u64,
        server: usize::try_from(int(compound, "server")?).map_err(|_| AttachmentError::Decode)?,
        ram: tag_u128(get(compound, "ram")?)?,
        held: decode_amounts(compound, "held")?,
        steps,
        cancelled: matches!(compound.get(&"cancelled".into()), Some(Tag::Byte(1))),
    })
}

/// Les supports d'un serveur, à leur place (un compound vide pour une place libre).
pub fn encode_server_media(media: &[Option<MediumRecord>]) -> Tag {
    Tag::List(media.iter().map(|medium| Tag::Compound(medium.as_ref().map(encode_medium).unwrap_or_default())).collect())
}

pub fn decode_server_media(tag: &Tag) -> Result<Vec<Option<MediumRecord>>, AttachmentError> {
    let Tag::List(entries) = tag else { return Err(AttachmentError::Decode) };
    entries
        .iter()
        .map(|entry| {
            let entry = compound_of(entry)?;
            if entry.is_empty() { Ok(None) } else { decode_medium(entry).map(Some) }
        })
        .collect()
}

pub fn decode_medium(compound: &Compound) -> Result<MediumRecord, AttachmentError> {
    let family = usize::try_from(int(compound, "family")?)
        .ok()
        .and_then(|index| MediumFamily::ALL.get(index).copied())
        .ok_or(AttachmentError::Decode)?;
    Ok(MediumRecord { family, tier: tier_of(int(compound, "tier")?)?, contents: decode_contents(compound)? })
}

fn encode_level(level: &SavedLevel) -> Result<Compound, AttachmentError> {
    let cables = level.cables.iter().map(|&(pos, kind)| Tag::Compound(encode_cable(pos, kind))).collect();
    let devices = level
        .devices
        .iter()
        .map(|device| {
            let slots = device
                .slots
                .iter()
                .map(|slot| Tag::Compound(slot.as_ref().map(encode_medium).unwrap_or_default()))
                .collect();
            let mut entry: Compound = [
                ("id".into(), Tag::Long(device.id as i64)),
                ("pos".into(), pos_tag(device.pos)),
                ("kind".into(), Tag::Int(kind_code(device.kind))),
                ("priority".into(), Tag::Int(device.priority)),
                ("energy".into(), Tag::Long(device.energy as i64)),
                ("slots".into(), Tag::List(slots)),
            ]
            .into();
            if let Some(network) = device.network {
                entry.insert("network".into(), Tag::Long(network as i64));
            }
            if !device.servers.is_empty() {
                let codes = device.servers.iter().map(|server| server.map_or(-1, server_code)).collect();
                entry.insert("servers".into(), Tag::IntArray(codes));
            }
            if let Some(port) = &device.port {
                entry.insert("port".into(), Tag::Compound(encode_port(port)));
            }
            if device.parts.iter().any(Option::is_some) {
                entry.insert("parts".into(), encode_parts(&device.parts));
            }
            if device.programs.iter().any(Option::is_some) {
                let programs = device
                    .programs
                    .iter()
                    .map(|program| Tag::Compound(program.as_ref().map(encode_program).unwrap_or_default()))
                    .collect();
                entry.insert("programs".into(), Tag::List(programs));
            }
            Tag::Compound(entry)
        })
        .collect();
    let drops = level
        .drops
        .iter()
        .map(|(pos, drop)| {
            let what = match drop {
                DropRecord::Medium(record) => ("medium".into(), Tag::Compound(encode_medium(record))),
                DropRecord::Server(kind, media, parts) => {
                    let mut server: Compound =
                        [("kind".into(), Tag::Int(server_code(*kind))), ("media".into(), encode_server_media(media))].into();
                    if !parts.is_empty() {
                        server.insert("parts".into(), encode_parts(parts));
                    }
                    ("server".into(), Tag::Compound(server))
                }
                DropRecord::Key(program) => ("key".into(), Tag::Compound(program.as_ref().map(encode_program).unwrap_or_default())),
                DropRecord::Part(part) => ("part".into(), Tag::Int(part_code(Some(*part)))),
                DropRecord::Items(identity, amount) => {
                    let items: Compound = [("item".into(), Tag::Compound(identity.clone())), ("count".into(), u128_tag(*amount))].into();
                    ("items".into(), Tag::Compound(items))
                }
            };
            Tag::Compound([("pos".into(), pos_tag(*pos)), what].into())
        })
        .collect();
    let orders = level.orders.iter().map(|order| Tag::Compound(encode_order(order))).collect();
    Ok([
        ("version".into(), Tag::Int(5)),
        ("orders".into(), Tag::List(orders)),
        ("cables".into(), Tag::List(cables)),
        ("devices".into(), Tag::List(devices)),
        ("next_device".into(), Tag::Long(level.next_device as i64)),
        ("next_network".into(), Tag::Long(level.next_network as i64)),
        ("drops".into(), Tag::List(drops)),
    ]
    .into())
}

fn decode_level(compound: &Compound) -> Result<SavedLevel, AttachmentError> {
    if compound.is_empty() {
        return Ok(SavedLevel::default());
    }
    // Version 1 : sans baies ni serveurs ; 2 : sans ports ; 3 : sans fibre, switch ni faisceau ;
    // 4 : sans autocraft. Elles se relisent telles quelles.
    if !matches!(int(compound, "version")?, 1..=5) {
        return Err(AttachmentError::Decode);
    }
    let cables = list(compound, "cables")?.iter().map(|tag| decode_cable(compound_of(tag)?)).collect::<Result<_, _>>()?;
    let devices = list(compound, "devices")?
        .iter()
        .map(|tag| {
            let entry = compound_of(tag)?;
            let slots = list(entry, "slots")?
                .iter()
                .map(|slot| {
                    let slot = compound_of(slot)?;
                    if slot.is_empty() { Ok(None) } else { decode_medium(slot).map(Some) }
                })
                .collect::<Result<_, _>>()?;
            Ok(DeviceRecord {
                id: long(entry, "id")? as u64,
                pos: tag_pos(get(entry, "pos")?)?,
                kind: kind_of(int(entry, "kind")?)?,
                priority: int(entry, "priority")?,
                energy: long(entry, "energy")? as u64,
                network: entry.get(&"network".into()).map(|_| long(entry, "network").map(|v| v as u64)).transpose()?,
                slots,
                servers: match entry.get(&"servers".into()) {
                    Some(Tag::IntArray(codes)) => codes.iter().map(|&code| server_of(code)).collect(),
                    None => Vec::new(),
                    Some(_) => return Err(AttachmentError::Decode),
                },
                port: entry.get(&"port".into()).map(|port| compound_of(port).and_then(decode_port)).transpose()?,
                parts: entry.get(&"parts".into()).map(decode_parts).transpose()?.unwrap_or_default(),
                programs: list(entry, "programs")?
                    .iter()
                    .map(|program| {
                        let program = compound_of(program)?;
                        if program.is_empty() { Ok(None) } else { decode_program(program).map(Some) }
                    })
                    .collect::<Result<_, _>>()?,
            })
        })
        .collect::<Result<_, _>>()?;
    let drops = list(compound, "drops")?
        .iter()
        .map(|tag| {
            let entry = compound_of(tag)?;
            let drop = if let Some(server) = entry.get(&"server".into()) {
                let server = compound_of(server)?;
                let kind = server_of(int(server, "kind")?).ok_or(AttachmentError::Decode)?;
                let parts = server.get(&"parts".into()).map(decode_parts).transpose()?.unwrap_or_default();
                DropRecord::Server(kind, decode_server_media(get(server, "media")?)?, parts)
            } else if let Some(program) = entry.get(&"key".into()) {
                let program = compound_of(program)?;
                DropRecord::Key(if program.is_empty() { None } else { Some(decode_program(program)?) })
            } else if entry.get(&"part".into()).is_some() {
                DropRecord::Part(part_of(int(entry, "part")?)?.ok_or(AttachmentError::Decode)?)
            } else if let Some(items) = entry.get(&"items".into()) {
                let items = compound_of(items)?;
                DropRecord::Items(compound_of(get(items, "item")?)?.clone(), tag_u128(get(items, "count")?)?)
            } else {
                DropRecord::Medium(decode_medium(compound_of(get(entry, "medium")?)?)?)
            };
            Ok((tag_pos(get(entry, "pos")?)?, drop))
        })
        .collect::<Result<_, _>>()?;
    Ok(SavedLevel {
        cables,
        devices,
        next_device: long(compound, "next_device")? as u64,
        next_network: long(compound, "next_network")? as u64,
        drops,
        orders: list(compound, "orders")?.iter().map(|order| decode_order(compound_of(order)?)).collect::<Result<_, _>>()?,
    })
}
