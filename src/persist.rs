//! Sauvegarde de l'état d'un niveau dans un Attachment de niveau.
//!
//! Les objets y sont écrits par leur identité durable (le NBT de l'objet), jamais par la clé de
//! session du moteur. Le codec ne voit pas le jeu : la traduction clé ↔ identité se fait avant,
//! avec l'[`ItemTable`].

use mod_api::{AttachmentCodec, AttachmentError, AttachmentType, Compound, Host, Tag};
use nexus_engine::{
    CableKind, DeviceId, DeviceKind, EngineState, Medium, MediumFamily, NetworkId, Pos, SavedDevice,
    SavedMedium, Tier,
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
    pub cables: Vec<(Pos, Tier)>,
    pub devices: Vec<DeviceRecord>,
    pub next_device: u64,
    pub next_network: u64,
    /// Supports sortis d'un lecteur cassé, pas encore tombés au sol.
    pub drops: Vec<(Pos, MediumRecord)>,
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
    pub fn of(state: &EngineState, drops: &[(Pos, Medium)], items: &ItemTable) -> Self {
        let record = |saved: &SavedMedium| MediumRecord::of(&saved.restore(), items);
        SavedLevel {
            cables: state.cables.iter().map(|&(pos, CableKind::Copper(tier))| (pos, tier)).collect(),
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
                })
                .collect(),
            next_device: state.next_device,
            next_network: state.next_network,
            drops: drops.iter().map(|(pos, medium)| (*pos, MediumRecord::of(medium, items))).collect(),
        }
    }

    pub fn restore(self, host: &dyn Host, items: &mut ItemTable) -> (EngineState, Vec<(Pos, Medium)>) {
        let mut saved = |record: MediumRecord| SavedMedium::of(&record.restore(host, items));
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
                slots: device.slots.into_iter().map(|slot| slot.map(&mut saved)).collect(),
            })
            .collect();
        let state = EngineState {
            cables: self.cables.into_iter().map(|(pos, tier)| (pos, CableKind::Copper(tier))).collect(),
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
    }
}

fn kind_of(code: i32) -> Result<DeviceKind, AttachmentError> {
    match code {
        0 => Ok(DeviceKind::DesktopDrive),
        1 => Ok(DeviceKind::Pc),
        2 => Ok(DeviceKind::Rack),
        _ => Err(AttachmentError::Decode),
    }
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

fn decode_medium(compound: &Compound) -> Result<MediumRecord, AttachmentError> {
    let family = usize::try_from(int(compound, "family")?)
        .ok()
        .and_then(|index| MediumFamily::ALL.get(index).copied())
        .ok_or(AttachmentError::Decode)?;
    Ok(MediumRecord { family, tier: tier_of(int(compound, "tier")?)?, contents: decode_contents(compound)? })
}

fn encode_level(level: &SavedLevel) -> Result<Compound, AttachmentError> {
    let cables = level
        .cables
        .iter()
        .map(|&(pos, tier)| Tag::Compound([("pos".into(), pos_tag(pos)), ("tier".into(), Tag::Int(i32::from(tier.number())))].into()))
        .collect();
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
            Tag::Compound(entry)
        })
        .collect();
    let drops = level
        .drops
        .iter()
        .map(|(pos, record)| Tag::Compound([("pos".into(), pos_tag(*pos)), ("medium".into(), Tag::Compound(encode_medium(record)))].into()))
        .collect();
    Ok([
        ("version".into(), Tag::Int(1)),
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
    if int(compound, "version")? != 1 {
        return Err(AttachmentError::Decode);
    }
    let cables = list(compound, "cables")?
        .iter()
        .map(|tag| {
            let entry = compound_of(tag)?;
            Ok((tag_pos(get(entry, "pos")?)?, tier_of(int(entry, "tier")?)?))
        })
        .collect::<Result<_, _>>()?;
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
            })
        })
        .collect::<Result<_, _>>()?;
    let drops = list(compound, "drops")?
        .iter()
        .map(|tag| {
            let entry = compound_of(tag)?;
            Ok((tag_pos(get(entry, "pos")?)?, decode_medium(compound_of(get(entry, "medium")?)?)?))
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
