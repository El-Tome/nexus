//! Sauvegarde de l'état d'un niveau dans un Attachment de niveau.
//!
//! Les objets y sont écrits par leur identité durable (le NBT de l'objet), jamais par la clé de
//! session du moteur. Le codec ne voit pas le jeu : la traduction clé ↔ identité se fait avant,
//! avec l'[`ItemTable`].

use mod_api::{AttachmentCodec, AttachmentError, AttachmentType, Compound, Host, Tag};
use nexus_engine::{
    CableKind, DeviceId, DeviceKind, EngineState, FilterRule, MatchMode, Medium, MediumFamily, NetworkId, OrderId,
    Part, PortFilter, Pos, Processor, Program, ProgramKind, RamStick, ResourceKey, SavedDevice, SavedMachineLot,
    SavedMedium, SavedOrder, SavedPort, SavedStep, ServerKind, Side, Tier, CERTAIN, MAX_TRIES_FACTOR, Rule, RuleAction, Trigger, ItemShare,
    Link, LinkId, ShareEntry, ShareEvent, Shares,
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
    /// Les liens entre réseaux d'amis (depuis la version 6).
    pub links: Vec<LinkRecord>,
    pub next_link: u64,
    /// Les liaisons satellite de ce niveau : (réseau d'ici, dimension, réseau de là-bas).
    pub satellites: Vec<(u64, String, u64)>,
    /// Le propriétaire de chaque réseau pour le partage : (réseau, UUID du joueur).
    pub owners: Vec<(u64, u128)>,
}

/// Un lien entre réseaux d'amis, ses objets par leur identité.
#[derive(Clone, Debug)]
pub struct LinkRecord {
    pub id: u64,
    pub networks: [u64; 2],
    pub shares: [SharesRecord; 2],
    pub cut: bool,
    pub journal: Vec<EntryRecord>,
}

#[derive(Clone, Debug, Default)]
pub struct SharesRecord {
    /// (identité, écriture, plafond).
    pub items: Vec<(Compound, bool, Option<u128>)>,
    pub machines: Vec<u64>,
    pub cores: u32,
}

#[derive(Clone, Debug)]
pub struct EntryRecord {
    pub tick: u64,
    pub by: u64,
    pub event: u8,
    pub identity: Compound,
    pub amount: u128,
}

impl LinkRecord {
    fn of(id: LinkId, link: &Link, items: &ItemTable) -> Self {
        let shares = |shares: &Shares| SharesRecord {
            items: shares.items.iter().map(|share| (identity(items, share.key), share.write, share.cap)).collect(),
            machines: shares.machines.iter().map(|machine| machine.0).collect(),
            cores: shares.cores,
        };
        LinkRecord {
            id: id.0,
            networks: link.networks.map(|network| network.0),
            shares: [shares(&link.shares[0]), shares(&link.shares[1])],
            cut: link.cut,
            journal: link
                .journal
                .iter()
                .map(|entry| EntryRecord {
                    tick: entry.tick,
                    by: entry.by.0,
                    event: match entry.event {
                        ShareEvent::Took => 0,
                        ShareEvent::Stored => 1,
                        ShareEvent::Crafted => 2,
                    },
                    identity: identity(items, entry.key),
                    amount: entry.amount,
                })
                .collect(),
        }
    }

    fn restore(self, host: &dyn Host, items: &mut ItemTable) -> (LinkId, Link) {
        let mut shares = |record: SharesRecord| Shares {
            items: record
                .items
                .into_iter()
                .map(|(identity, write, cap)| ItemShare { key: items.key_of_saved(host, identity), write, cap })
                .collect(),
            machines: record.machines.into_iter().map(DeviceId).collect(),
            cores: record.cores,
        };
        let [first, second] = self.shares;
        let shares = [shares(first), shares(second)];
        let journal = self
            .journal
            .into_iter()
            .map(|entry| ShareEntry {
                tick: entry.tick,
                by: NetworkId(entry.by),
                event: match entry.event {
                    0 => ShareEvent::Took,
                    1 => ShareEvent::Stored,
                    _ => ShareEvent::Crafted,
                },
                key: items.key_of_saved(host, entry.identity),
                amount: entry.amount,
            })
            .collect();
        (LinkId(self.id), Link { networks: self.networks.map(NetworkId), shares, cut: self.cut, journal })
    }
}

fn encode_link(link: &LinkRecord) -> Compound {
    let shares = |shares: &SharesRecord| {
        let items = shares
            .items
            .iter()
            .map(|(identity, write, cap)| {
                let mut entry: Compound =
                    [("item".into(), Tag::Compound(identity.clone())), ("write".into(), Tag::Byte(i8::from(*write)))].into();
                if let Some(cap) = cap {
                    entry.insert("cap".into(), u128_tag(*cap));
                }
                Tag::Compound(entry)
            })
            .collect();
        let machines = shares.machines.iter().map(|&machine| machine as i64).collect();
        Tag::Compound(
            [("items".into(), Tag::List(items)), ("machines".into(), Tag::LongArray(machines)), ("cores".into(), Tag::Int(shares.cores as i32))]
                .into(),
        )
    };
    let journal = link
        .journal
        .iter()
        .map(|entry| {
            Tag::Compound(
                [
                    ("tick".into(), Tag::Long(entry.tick as i64)),
                    ("by".into(), Tag::Long(entry.by as i64)),
                    ("event".into(), Tag::Int(i32::from(entry.event))),
                    ("item".into(), Tag::Compound(entry.identity.clone())),
                    ("amount".into(), u128_tag(entry.amount)),
                ]
                .into(),
            )
        })
        .collect();
    [
        ("id".into(), Tag::Long(link.id as i64)),
        ("networks".into(), Tag::LongArray(link.networks.iter().map(|&id| id as i64).collect())),
        ("shares".into(), Tag::List(link.shares.iter().map(shares).collect())),
        ("cut".into(), Tag::Byte(i8::from(link.cut))),
        ("journal".into(), Tag::List(journal)),
    ]
    .into()
}

fn decode_link(compound: &Compound) -> Result<LinkRecord, AttachmentError> {
    let networks = match get(compound, "networks")? {
        Tag::LongArray(v) if v.len() == 2 => [v[0] as u64, v[1] as u64],
        _ => return Err(AttachmentError::Decode),
    };
    let byte = |compound: &Compound, key: &str| matches!(compound.get(&key.into()), Some(Tag::Byte(1)));
    let shares = list(compound, "shares")?
        .iter()
        .map(|tag| {
            let shares = compound_of(tag)?;
            let items = list(shares, "items")?
                .iter()
                .map(|item| {
                    let item = compound_of(item)?;
                    let cap = item.get(&"cap".into()).map(tag_u128).transpose()?;
                    Ok((compound_of(get(item, "item")?)?.clone(), byte(item, "write"), cap))
                })
                .collect::<Result<Vec<_>, AttachmentError>>()?;
            let machines = match shares.get(&"machines".into()) {
                Some(Tag::LongArray(v)) => v.iter().map(|&id| id as u64).collect(),
                _ => Vec::new(),
            };
            Ok(SharesRecord { items, machines, cores: int(shares, "cores")?.max(0) as u32 })
        })
        .collect::<Result<Vec<_>, AttachmentError>>()?;
    let [first, second]: [SharesRecord; 2] = shares.try_into().map_err(|_| AttachmentError::Decode)?;
    let journal = list(compound, "journal")?
        .iter()
        .map(|tag| {
            let entry = compound_of(tag)?;
            Ok(EntryRecord {
                tick: long(entry, "tick")? as u64,
                by: long(entry, "by")? as u64,
                event: int(entry, "event")?.clamp(0, 2) as u8,
                identity: compound_of(get(entry, "item")?)?.clone(),
                amount: tag_u128(get(entry, "amount")?)?,
            })
        })
        .collect::<Result<Vec<_>, AttachmentError>>()?;
    Ok(LinkRecord { id: long(compound, "id")? as u64, networks, shares: [first, second], cut: byte(compound, "cut"), journal })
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
    /// La chance d'un traitement, en millionièmes.
    pub chance: u32,
    /// Son facteur d'essais max (3 par défaut).
    pub max_tries: u32,
    /// La face de la machine de certains ingrédients : (identité, côté de 0 à 5).
    pub faces: Vec<(Compound, u8)>,
}

impl ProgramRecord {
    pub fn of(program: &Program, items: &ItemTable) -> Self {
        ProgramRecord {
            kind: program.kind(),
            priority: program.priority(),
            inputs: identities(items, program.inputs()),
            outputs: identities(items, program.outputs()),
            chance: program.chance(),
            max_tries: program.max_tries(),
            faces: program.faces().iter().map(|&(key, side)| (identity(items, key), side.index() as u8)).collect(),
        }
    }

    pub fn restore(self, host: &dyn Host, items: &mut ItemTable) -> Option<Program> {
        let inputs = keys(host, items, self.inputs);
        let outputs = keys(host, items, self.outputs);
        let faces: Vec<(ResourceKey, Side)> = self
            .faces
            .into_iter()
            .filter_map(|(identity, side)| Some((items.key_of_saved(host, identity), *Side::ALL.get(usize::from(side))?)))
            .collect();
        Program::new(self.kind, inputs, outputs).map(|program| {
            program.with_priority(self.priority).with_chance(self.chance).with_max_tries(self.max_tries).with_faces(faces)
        })
    }
}

/// Une étape de commande, son programme par ses identités.
#[derive(Clone, Debug)]
pub struct StepRecord {
    pub program: ProgramRecord,
    pub waiting: u128,
    pub needed: u128,
    pub made: u128,
    pub tries: u128,
    pub planned: u128,
    pub extra: u128,
}

/// Un lot d'automate dehors, ses objets par leur identité.
#[derive(Clone, Debug)]
pub struct MachineLotRecord {
    pub step: usize,
    pub automate: u64,
    pub size: u128,
    pub pushed: Vec<(Compound, u128)>,
    pub outputs: Vec<(Compound, u128)>,
    pub expected: Vec<(Compound, u128)>,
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
    pub steps: Vec<StepRecord>,
    pub cancelled: bool,
    pub machine_lots: Vec<MachineLotRecord>,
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
    /// Les programmes des clés d'un fabricateur ou d'un automate.
    pub programs: Vec<Option<ProgramRecord>>,
    /// Le côté de la machine d'un automate et son mode « attendre qu'elle soit vide ».
    pub automate: Option<(Side, bool)>,
    /// Les règles d'un planificateur, leur objet par son identité.
    pub rules: Vec<RuleRecord>,
}

/// Une règle de planificateur, son objet par son identité.
#[derive(Clone, Debug)]
pub struct RuleRecord {
    pub trigger: Trigger,
    pub item: Option<Compound>,
    pub action: RuleAction,
}

impl RuleRecord {
    fn of(rule: &Rule, items: &ItemTable) -> Self {
        RuleRecord { trigger: rule.trigger, item: rule.key.map(|key| identity(items, key)), action: rule.action }
    }

    fn restore(self, host: &dyn Host, items: &mut ItemTable) -> Rule {
        Rule { trigger: self.trigger, key: self.item.map(|item| items.key_of_saved(host, item)), action: self.action }
    }
}

/// Une règle : son déclencheur (0 éteint, 1 sous, 2 au-dessus, 3 intervalle, 4 redstone,
/// 5 énergie sous, 6 chaleur au-dessus) et sa valeur, son objet, son action (0 signal,
/// 1 commande, 2 couper les ports, 3 activer les ports) et sa quantité.
fn encode_rule(rule: &RuleRecord) -> Compound {
    let (trigger, value) = match rule.trigger {
        Trigger::Off => (0, 0),
        Trigger::Below(threshold) => (1, threshold),
        Trigger::Above(threshold) => (2, threshold),
        Trigger::Every(seconds) => (3, u128::from(seconds)),
        Trigger::Redstone => (4, 0),
        Trigger::EnergyBelow(threshold) => (5, threshold),
        Trigger::HeatAbove(threshold) => (6, threshold),
    };
    let (action, amount) = match rule.action {
        RuleAction::Signal => (0, 0),
        RuleAction::Craft(amount) => (1, amount),
        RuleAction::PortsOff => (2, 0),
        RuleAction::PortsOn => (3, 0),
    };
    let mut entry: Compound = [
        ("trigger".into(), Tag::Int(trigger)),
        ("value".into(), u128_tag(value)),
        ("action".into(), Tag::Int(action)),
        ("amount".into(), u128_tag(amount)),
    ]
    .into();
    if let Some(item) = &rule.item {
        entry.insert("item".into(), Tag::Compound(item.clone()));
    }
    entry
}

fn decode_rule(entry: &Compound) -> Result<RuleRecord, AttachmentError> {
    let value = tag_u128(get(entry, "value")?)?;
    let trigger = match int(entry, "trigger")? {
        0 => Trigger::Off,
        1 => Trigger::Below(value),
        2 => Trigger::Above(value),
        3 => Trigger::Every(u32::try_from(value).unwrap_or(u32::MAX)),
        4 => Trigger::Redstone,
        5 => Trigger::EnergyBelow(value),
        6 => Trigger::HeatAbove(value),
        _ => return Err(AttachmentError::Decode),
    };
    let action = match int(entry, "action")? {
        0 => RuleAction::Signal,
        1 => RuleAction::Craft(tag_u128(get(entry, "amount")?)?),
        2 => RuleAction::PortsOff,
        3 => RuleAction::PortsOn,
        _ => return Err(AttachmentError::Decode),
    };
    let item = entry.get(&"item".into()).map(compound_of).transpose()?.cloned();
    Ok(RuleRecord { trigger, item, action })
}

/// Le côté et le filtre d'un port, ses objets par leur identité.
#[derive(Clone, Debug)]
pub struct PortRecord {
    pub face: Side,
    pub whitelist: bool,
    pub cells: Vec<Option<(Compound, MatchMode)>>,
    /// Un port de sortie qui commande ce qui manque.
    pub auto_order: bool,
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
        PortRecord { face: port.face, whitelist: port.filter.whitelist, cells, auto_order: port.auto_order }
    }

    fn restore(self, host: &dyn Host, items: &mut ItemTable) -> SavedPort {
        let cells: Vec<Option<FilterRule>> = self
            .cells
            .into_iter()
            .map(|cell| cell.map(|(identity, mode)| FilterRule { key: items.key_of_saved(host, identity), mode }))
            .collect();
        SavedPort { face: self.face, filter: PortFilter::new(self.whitelist, cells), auto_order: self.auto_order }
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
                    automate: device.automate,
                    rules: device.rules.iter().map(|rule| RuleRecord::of(rule, items)).collect(),
                })
                .collect(),
            next_device: state.next_device,
            next_network: state.next_network,
            drops: drops.iter().map(|(pos, drop)| (*pos, DropRecord::of(drop, items))).collect(),
            links: state.links.iter().map(|(id, link)| LinkRecord::of(*id, link, items)).collect(),
            next_link: state.next_link,
            satellites: Vec::new(),
            owners: Vec::new(),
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
                    steps: order
                        .steps
                        .iter()
                        .map(|step| StepRecord {
                            program: ProgramRecord::of(&step.program, items),
                            waiting: step.waiting,
                            needed: step.needed,
                            made: step.made,
                            tries: step.tries,
                            planned: step.planned,
                            extra: step.extra,
                        })
                        .collect(),
                    cancelled: order.cancelled,
                    machine_lots: order
                        .machine_lots
                        .iter()
                        .map(|lot| MachineLotRecord {
                            step: lot.step,
                            automate: lot.automate.0,
                            size: lot.size,
                            pushed: identities(items, &lot.pushed),
                            outputs: identities(items, &lot.outputs),
                            expected: identities(items, &lot.expected),
                        })
                        .collect(),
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
                automate: device.automate,
                rules: device.rules.into_iter().map(|rule| rule.restore(host, items)).collect(),
                // Les modules d'un échangeur sont dans le conteneur du bloc : il les recopie au
                // premier tick.
                coolers: Vec::new(),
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
                steps: order
                    .steps
                    .into_iter()
                    .filter_map(|step| {
                        Some(SavedStep {
                            program: step.program.restore(host, items)?,
                            waiting: step.waiting,
                            needed: step.needed,
                            made: step.made,
                            tries: step.tries,
                            planned: step.planned,
                            extra: step.extra,
                        })
                    })
                    .collect(),
                cancelled: order.cancelled,
                machine_lots: order
                    .machine_lots
                    .into_iter()
                    .map(|lot| SavedMachineLot {
                        step: lot.step,
                        automate: DeviceId(lot.automate),
                        size: lot.size,
                        pushed: keys(host, items, lot.pushed),
                        outputs: keys(host, items, lot.outputs),
                        expected: keys(host, items, lot.expected),
                    })
                    .collect(),
            })
            .collect();
        let links = self.links.into_iter().map(|link| link.restore(host, items)).collect();
        let state = EngineState {
            cables: self.cables,
            devices,
            next_device: self.next_device,
            next_network: self.next_network,
            orders,
            links,
            next_link: self.next_link,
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
        DeviceKind::Automate => 50,
        DeviceKind::Scheduler => 60,
        DeviceKind::Ups(tier) => 70 + i32::from(tier.number()),
        DeviceKind::Exchanger => 80,
        DeviceKind::AccessPoint(tier) => 90 + i32::from(tier.number()),
        DeviceKind::Satellite => 100,
        DeviceKind::Charger => 110,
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
        50 => Ok(DeviceKind::Automate),
        60 => Ok(DeviceKind::Scheduler),
        71..=72 => Ok(DeviceKind::Ups(tier_of(code - 70)?)),
        80 => Ok(DeviceKind::Exchanger),
        91..=93 => Ok(DeviceKind::AccessPoint(tier_of(code - 90)?)),
        100 => Ok(DeviceKind::Satellite),
        110 => Ok(DeviceKind::Charger),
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
        ("auto_order".into(), Tag::Byte(i8::from(port.auto_order))),
        ("cells".into(), Tag::List(cells)),
    ]
    .into()
}

fn decode_port(compound: &Compound) -> Result<PortRecord, AttachmentError> {
    let face = usize::try_from(int(compound, "face")?).ok().and_then(|i| Side::ALL.get(i).copied()).ok_or(AttachmentError::Decode)?;
    let whitelist = matches!(compound.get(&"whitelist".into()), Some(Tag::Byte(1)));
    let auto_order = matches!(compound.get(&"auto_order".into()), Some(Tag::Byte(1)));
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
    Ok(PortRecord { face, whitelist, cells, auto_order })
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

/// Code d'un serveur : 0 = serveur de stockage, 1 = avancé, 2 = calcul, 3 et 4 = modules
/// onduleur niveaux 1 et 2.
pub fn server_code(kind: ServerKind) -> i32 {
    match kind {
        ServerKind::Storage => 0,
        ServerKind::AdvancedStorage => 1,
        ServerKind::Compute => 2,
        ServerKind::Ups(Tier::One) => 3,
        ServerKind::Ups(_) => 4,
        ServerKind::Network => 5,
    }
}

pub fn server_of(code: i32) -> Option<ServerKind> {
    match code {
        0 => Some(ServerKind::Storage),
        1 => Some(ServerKind::AdvancedStorage),
        2 => Some(ServerKind::Compute),
        3 => Some(ServerKind::Ups(Tier::One)),
        4 => Some(ServerKind::Ups(Tier::Two)),
        5 => Some(ServerKind::Network),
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
    let mut program_tag: Compound = [
        ("kind".into(), Tag::Int(kind)),
        ("priority".into(), Tag::Int(program.priority)),
        ("inputs".into(), encode_amounts(&program.inputs)),
        ("outputs".into(), encode_amounts(&program.outputs)),
    ]
    .into();
    if program.chance < CERTAIN {
        program_tag.insert("chance".into(), Tag::Int(program.chance as i32));
    }
    if program.max_tries != MAX_TRIES_FACTOR as u32 {
        program_tag.insert("max_tries".into(), Tag::Int(program.max_tries as i32));
    }
    if !program.faces.is_empty() {
        let faces = program
            .faces
            .iter()
            .map(|(identity, side)| Tag::Compound([("item".into(), Tag::Compound(identity.clone())), ("side".into(), Tag::Int(i32::from(*side)))].into()))
            .collect();
        program_tag.insert("faces".into(), Tag::List(faces));
    }
    program_tag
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
        chance: match compound.get(&"chance".into()) {
            Some(Tag::Int(chance)) => u32::try_from(*chance).unwrap_or(CERTAIN),
            _ => CERTAIN,
        },
        max_tries: match compound.get(&"max_tries".into()) {
            Some(Tag::Int(factor)) => u32::try_from(*factor).unwrap_or(MAX_TRIES_FACTOR as u32),
            _ => MAX_TRIES_FACTOR as u32,
        },
        faces: list(compound, "faces")?
            .iter()
            .map(|tag| {
                let entry = compound_of(tag)?;
                Ok((compound_of(get(entry, "item")?)?.clone(), int(entry, "side")?.clamp(0, 5) as u8))
            })
            .collect::<Result<_, AttachmentError>>()?,
    })
}

fn encode_order(order: &OrderRecord) -> Compound {
    let steps = order
        .steps
        .iter()
        .map(|step| {
            Tag::Compound(
                [
                    ("program".into(), Tag::Compound(encode_program(&step.program))),
                    ("waiting".into(), u128_tag(step.waiting)),
                    ("needed".into(), u128_tag(step.needed)),
                    ("made".into(), u128_tag(step.made)),
                    ("tries".into(), u128_tag(step.tries)),
                    ("planned".into(), u128_tag(step.planned)),
                    ("extra".into(), u128_tag(step.extra)),
                ]
                .into(),
            )
        })
        .collect();
    let lots = order
        .machine_lots
        .iter()
        .map(|lot| {
            Tag::Compound(
                [
                    ("step".into(), Tag::Int(lot.step as i32)),
                    ("automate".into(), Tag::Long(lot.automate as i64)),
                    ("size".into(), u128_tag(lot.size)),
                    ("pushed".into(), encode_amounts(&lot.pushed)),
                    ("outputs".into(), encode_amounts(&lot.outputs)),
                    ("expected".into(), encode_amounts(&lot.expected)),
                ]
                .into(),
            )
        })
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
        ("machine_lots".into(), Tag::List(lots)),
        ("cancelled".into(), Tag::Byte(i8::from(order.cancelled))),
    ]
    .into()
}

/// Une quantité, ou celle-ci si elle manque (une étape écrite avant les crafts à probabilité).
fn u128_or(compound: &Compound, key: &str, fallback: u128) -> Result<u128, AttachmentError> {
    compound.get(&key.into()).map_or(Ok(fallback), tag_u128)
}

fn decode_order(compound: &Compound) -> Result<OrderRecord, AttachmentError> {
    let steps = list(compound, "steps")?
        .iter()
        .map(|step| {
            let step = compound_of(step)?;
            let program = decode_program(compound_of(get(step, "program")?)?)?;
            let waiting = tag_u128(get(step, "waiting")?)?;
            Ok(StepRecord {
                program,
                waiting,
                needed: u128_or(step, "needed", 0)?,
                made: u128_or(step, "made", 0)?,
                tries: u128_or(step, "tries", 0)?,
                planned: u128_or(step, "planned", waiting)?,
                extra: u128_or(step, "extra", 0)?,
            })
        })
        .collect::<Result<_, _>>()?;
    let machine_lots = list(compound, "machine_lots")?
        .iter()
        .map(|lot| {
            let lot = compound_of(lot)?;
            Ok(MachineLotRecord {
                step: usize::try_from(int(lot, "step")?).map_err(|_| AttachmentError::Decode)?,
                automate: long(lot, "automate")? as u64,
                size: tag_u128(get(lot, "size")?)?,
                pushed: decode_amounts(lot, "pushed")?,
                outputs: decode_amounts(lot, "outputs")?,
                expected: decode_amounts(lot, "expected")?,
            })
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
        machine_lots,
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
            if let Some((face, wait_empty)) = device.automate {
                let automate: Compound = [("face".into(), Tag::Int(face.index() as i32)), ("wait".into(), Tag::Byte(i8::from(wait_empty)))].into();
                entry.insert("automate".into(), Tag::Compound(automate));
            }
            if device.rules.iter().any(|rule| rule.trigger != Trigger::Off) {
                entry.insert("rules".into(), Tag::List(device.rules.iter().map(|rule| Tag::Compound(encode_rule(rule))).collect()));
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
        ("version".into(), Tag::Int(6)),
        ("orders".into(), Tag::List(orders)),
        ("links".into(), Tag::List(level.links.iter().map(|link| Tag::Compound(encode_link(link))).collect())),
        ("next_link".into(), Tag::Long(level.next_link as i64)),
        (
            "owners".into(),
            Tag::List(
                level
                    .owners
                    .iter()
                    .map(|&(network, player)| {
                        Tag::Compound([("network".into(), Tag::Long(network as i64)), ("player".into(), u128_tag(player))].into())
                    })
                    .collect(),
            ),
        ),
        (
            "satellites".into(),
            Tag::List(
                level
                    .satellites
                    .iter()
                    .map(|(here, dimension, there)| {
                        Tag::Compound(
                            [
                                ("here".into(), Tag::Long(*here as i64)),
                                ("dimension".into(), Tag::String(dimension.as_str().into())),
                                ("there".into(), Tag::Long(*there as i64)),
                            ]
                            .into(),
                        )
                    })
                    .collect(),
            ),
        ),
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
    if !matches!(int(compound, "version")?, 1..=6) {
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
                rules: list(entry, "rules")?.iter().map(|rule| decode_rule(compound_of(rule)?)).collect::<Result<_, _>>()?,
                automate: match entry.get(&"automate".into()) {
                    Some(automate) => {
                        let automate = compound_of(automate)?;
                        let face = usize::try_from(int(automate, "face")?).ok().and_then(|i| Side::ALL.get(i).copied()).ok_or(AttachmentError::Decode)?;
                        Some((face, matches!(automate.get(&"wait".into()), Some(Tag::Byte(1)))))
                    }
                    None => None,
                },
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
        links: list(compound, "links")?.iter().map(|link| decode_link(compound_of(link)?)).collect::<Result<_, _>>()?,
        next_link: long(compound, "next_link").map_or(1, |next| next as u64),
        owners: list(compound, "owners")?
            .iter()
            .map(|tag| {
                let entry = compound_of(tag)?;
                Ok((long(entry, "network")? as u64, tag_u128(get(entry, "player")?)?))
            })
            .collect::<Result<_, AttachmentError>>()?,
        satellites: list(compound, "satellites")?
            .iter()
            .map(|tag| {
                let entry = compound_of(tag)?;
                let dimension = match get(entry, "dimension")? {
                    Tag::String(dimension) => dimension.to_string_lossy(),
                    _ => return Err(AttachmentError::Decode),
                };
                Ok((long(entry, "here")? as u64, dimension, long(entry, "there")? as u64))
            })
            .collect::<Result<_, AttachmentError>>()?,
    })
}
