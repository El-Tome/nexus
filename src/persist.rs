//! Sauvegarde de l'état d'un niveau dans un Attachment de niveau.
//!
//! Les objets y sont écrits par leur identité durable (le NBT de l'objet), jamais par la clé de
//! session du moteur. Le codec ne voit pas le jeu : la traduction clé ↔ identité se fait avant,
//! avec l'[`ItemTable`].

use mod_api::{AttachmentCodec, AttachmentError, AttachmentType, Compound, Host, Tag};
use nexus_engine::{
    CableKind, DeviceId, DeviceKind, EngineState, FilterRule, MatchMode, Medium, MediumFamily, NetworkId,
    PortFilter, Pos, SavedDevice, SavedMedium, SavedPort, ServerKind, Side, Tier,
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
}

/// Ce qui attend de tomber au sol : un support, ou un serveur avec ses supports.
#[derive(Clone, Debug)]
pub enum DropRecord {
    Medium(MediumRecord),
    Server(ServerKind, Vec<Option<MediumRecord>>),
}

/// Ce qu'un appareil cassé rend, côté moteur.
#[derive(Clone, Debug)]
pub enum Drop {
    Medium(Medium),
    Server(ServerKind, Vec<Option<Medium>>),
}

impl DropRecord {
    pub fn of(drop: &Drop, items: &ItemTable) -> Self {
        match drop {
            Drop::Medium(medium) => DropRecord::Medium(MediumRecord::of(medium, items)),
            Drop::Server(kind, media) => DropRecord::Server(
                *kind,
                media.iter().map(|medium| medium.as_ref().map(|medium| MediumRecord::of(medium, items))).collect(),
            ),
        }
    }

    pub fn restore(self, host: &dyn Host, items: &mut ItemTable) -> Drop {
        match self {
            DropRecord::Medium(record) => Drop::Medium(record.restore(host, items)),
            DropRecord::Server(kind, media) => {
                Drop::Server(kind, media.into_iter().map(|record| record.map(|record| record.restore(host, items))).collect())
            }
        }
    }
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
                })
                .collect(),
            next_device: state.next_device,
            next_network: state.next_network,
            drops: drops.iter().map(|(pos, drop)| (*pos, DropRecord::of(drop, items))).collect(),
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
            })
            .collect();
        let state = EngineState {
            cables: self.cables,
            devices,
            next_device: self.next_device,
            next_network: self.next_network,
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

/// Code d'un serveur : 0 = serveur de stockage, 1 = avancé.
pub fn server_code(kind: ServerKind) -> i32 {
    match kind {
        ServerKind::Storage => 0,
        ServerKind::AdvancedStorage => 1,
    }
}

pub fn server_of(code: i32) -> Option<ServerKind> {
    match code {
        0 => Some(ServerKind::Storage),
        1 => Some(ServerKind::AdvancedStorage),
        _ => None,
    }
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
            Tag::Compound(entry)
        })
        .collect();
    let drops = level
        .drops
        .iter()
        .map(|(pos, drop)| {
            let what = match drop {
                DropRecord::Medium(record) => ("medium".into(), Tag::Compound(encode_medium(record))),
                DropRecord::Server(kind, media) => {
                    let server: Compound = [("kind".into(), Tag::Int(server_code(*kind))), ("media".into(), encode_server_media(media))].into();
                    ("server".into(), Tag::Compound(server))
                }
            };
            Tag::Compound([("pos".into(), pos_tag(*pos)), what].into())
        })
        .collect();
    Ok([
        ("version".into(), Tag::Int(4)),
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
    // Version 1 : sans baies ni serveurs ; 2 : sans ports ; 3 : sans fibre, switch ni faisceau.
    // Elles se relisent telles quelles.
    if !matches!(int(compound, "version")?, 1..=4) {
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
            })
        })
        .collect::<Result<_, _>>()?;
    let drops = list(compound, "drops")?
        .iter()
        .map(|tag| {
            let entry = compound_of(tag)?;
            let drop = match entry.get(&"server".into()) {
                Some(server) => {
                    let server = compound_of(server)?;
                    let kind = server_of(int(server, "kind")?).ok_or(AttachmentError::Decode)?;
                    DropRecord::Server(kind, decode_server_media(get(server, "media")?)?)
                }
                None => DropRecord::Medium(decode_medium(compound_of(get(entry, "medium")?)?)?),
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
    })
}
