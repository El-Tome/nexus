//! Les paquets entre le serveur et le client.
//!
//! Le terminal reçoit le stock du réseau : une table des types (l'identité de chaque objet, en
//! NBT réseau, envoyée une fois par session) et des quantités. L'écran d'un port reçoit ses cases
//! de filtre. Les actions du joueur passent par les boutons du menu (`menu_button`), pas par un
//! paquet à nous.

use std::sync::{Arc, OnceLock};

use mod_api::{
    payload_schema_leaf, PayloadCodec, PayloadDecodeError, PayloadId, PayloadReader, PayloadWriter,
    Registrar, ToClient, VarInt, VarLong,
};

use crate::phone::{self, PhoneAction};
use crate::port::PortClient;
use crate::world::World;
use crate::scheduler::SchedulerClient;
use crate::terminal_client::TerminalClient;

/// Types ou quantités au plus par paquet : un gros stock part en plusieurs paquets.
pub const MAX_ENTRIES: usize = 2_048;
/// Taille max de l'identité d'un objet (une boîte de shulker pleine tient largement).
const MAX_NBT: usize = 1 << 20;

/// Le stock d'un terminal, ou ce qui en a changé. Les quantités sont plafonnées à `i64::MAX`.
#[derive(Debug, Default)]
pub struct TerminalUpdate {
    /// Oublier ce qu'on savait : une nouvelle session, ou un stock relu en entier.
    pub reset: bool,
    /// (type, identité en NBT réseau), pour les types que ce client ne connaît pas encore.
    pub types: Vec<(u32, Vec<u8>)>,
    /// (type, quantité) ; 0 retire le type de la grille.
    pub counts: Vec<(u32, u64)>,
    /// Les types que le réseau sait fabriquer, quand la liste a changé.
    pub craftable: Option<Vec<u32>>,
}

impl PayloadCodec for TerminalUpdate {
    fn encode(&self, out: &mut PayloadWriter) {
        out.bool(self.reset);
        out.list(&self.types, MAX_ENTRIES, |out, (key, nbt)| {
            VarInt(*key as i32).encode(out);
            out.bytes(nbt, MAX_NBT);
        });
        out.list(&self.counts, MAX_ENTRIES, |out, (key, count)| {
            VarInt(*key as i32).encode(out);
            VarLong(i64::try_from(*count).unwrap_or(i64::MAX)).encode(out);
        });
        out.bool(self.craftable.is_some());
        if let Some(craftable) = &self.craftable {
            out.list(craftable, MAX_ENTRIES, |out, key| VarInt(*key as i32).encode(out));
        }
    }

    fn decode(input: &mut PayloadReader<'_>) -> Result<Self, PayloadDecodeError> {
        let reset = input.bool()?;
        let types = input.list(MAX_ENTRIES, |input| {
            let key = VarInt::decode(input)?.0 as u32;
            Ok((key, input.bytes(MAX_NBT)?.to_vec()))
        })?;
        let counts = input.list(MAX_ENTRIES, |input| {
            let key = VarInt::decode(input)?.0 as u32;
            let count = VarLong::decode(input)?.0.max(0) as u64;
            Ok((key, count))
        })?;
        let craftable = if input.bool()? { Some(input.list(MAX_ENTRIES, |input| Ok(VarInt::decode(input)?.0 as u32))?) } else { None };
        Ok(TerminalUpdate { reset, types, counts, craftable })
    }

    fn schema(_: &mut Vec<std::any::TypeId>) -> u64 {
        payload_schema_leaf("nexus:terminal_update/2")
    }
}

/// Les cases de filtre d'un port, pour son écran.
#[derive(Debug, Default)]
pub struct PortUpdate {
    pub whitelist: bool,
    /// Un port de sortie qui commande ce qui manque.
    pub auto_order: bool,
    /// Une entrée par case, vide ou non.
    pub cells: Vec<Option<PortCell>>,
}

/// Une case de filtre : l'objet (en NBT réseau) et sa façon de comparer.
#[derive(Debug)]
pub struct PortCell {
    pub nbt: Vec<u8>,
    pub mode: u8,
    /// Le tag, pour le mode [`PortCell::TAG`].
    pub tag: String,
}

impl PortCell {
    pub const EXACT: u8 = 0;
    pub const MOD: u8 = 1;
    pub const TAG: u8 = 2;
}

/// Plus de cases qu'un port n'en a jamais : un paquet plus long est refusé.
const MAX_CELLS: usize = 16;

impl PayloadCodec for PortUpdate {
    fn encode(&self, out: &mut PayloadWriter) {
        out.bool(self.whitelist);
        out.bool(self.auto_order);
        out.list(&self.cells, MAX_CELLS, |out, cell| {
            out.bool(cell.is_some());
            if let Some(cell) = cell {
                out.bytes(&cell.nbt, MAX_NBT);
                VarInt(i32::from(cell.mode)).encode(out);
                out.string(&cell.tag);
            }
        });
    }

    fn decode(input: &mut PayloadReader<'_>) -> Result<Self, PayloadDecodeError> {
        let whitelist = input.bool()?;
        let auto_order = input.bool()?;
        let cells = input.list(MAX_CELLS, |input| {
            if !input.bool()? {
                return Ok(None);
            }
            let nbt = input.bytes(MAX_NBT)?.to_vec();
            let mode = u8::try_from(VarInt::decode(input)?.0).unwrap_or(PortCell::EXACT);
            let tag = input.string()?;
            Ok(Some(PortCell { nbt, mode, tag }))
        })?;
        Ok(PortUpdate { whitelist, auto_order, cells })
    }

    fn schema(_: &mut Vec<std::any::TypeId>) -> u64 {
        payload_schema_leaf("nexus:port_update/2")
    }
}

/// Le brouillon de l'onglet programmes du terminal, et ce qu'il fabrique.
#[derive(Debug, Default)]
pub struct ProgramUpdate {
    /// Les 9 cases de la grille, en NBT réseau, avec leurs quantités.
    pub grid: Vec<Option<Vec<u8>>>,
    /// Les 3 résultats : ceux d'un traitement, ou la recette d'établi de la grille en premier.
    pub outputs: Vec<Option<Vec<u8>>>,
    /// Ce qui vient de se passer (voir `programs::Notice`).
    pub notice: u8,
    /// Un traitement pour un automate, et sa chance en pourcent.
    pub processing: bool,
    pub chance: u8,
    /// Le facteur d'essais max d'un traitement.
    pub max_tries: u8,
    /// La face de chaque case d'ingrédient (0 : celle qui touche l'automate).
    pub faces: Vec<u8>,
}

fn encode_cells(out: &mut PayloadWriter, cells: &[Option<Vec<u8>>]) {
    out.list(cells, MAX_CELLS, |out, cell| {
        out.bool(cell.is_some());
        if let Some(nbt) = cell {
            out.bytes(nbt, MAX_NBT);
        }
    });
}

fn decode_cells(input: &mut PayloadReader<'_>) -> Result<Vec<Option<Vec<u8>>>, PayloadDecodeError> {
    input.list(MAX_CELLS, |input| if input.bool()? { Ok(Some(input.bytes(MAX_NBT)?.to_vec())) } else { Ok(None) })
}

impl PayloadCodec for ProgramUpdate {
    fn encode(&self, out: &mut PayloadWriter) {
        encode_cells(out, &self.grid);
        encode_cells(out, &self.outputs);
        VarInt(i32::from(self.notice)).encode(out);
        out.bool(self.processing);
        VarInt(i32::from(self.chance)).encode(out);
        VarInt(i32::from(self.max_tries)).encode(out);
        out.list(&self.faces, MAX_CELLS, |out, &face| VarInt(i32::from(face)).encode(out));
    }

    fn decode(input: &mut PayloadReader<'_>) -> Result<Self, PayloadDecodeError> {
        let grid = decode_cells(input)?;
        let outputs = decode_cells(input)?;
        let notice = u8::try_from(VarInt::decode(input)?.0).unwrap_or(0);
        let processing = input.bool()?;
        let chance = u8::try_from(VarInt::decode(input)?.0).unwrap_or(100);
        let max_tries = u8::try_from(VarInt::decode(input)?.0).unwrap_or(3);
        let faces = input.list(MAX_CELLS, |input| Ok(u8::try_from(VarInt::decode(input)?.0).unwrap_or(0).min(6)))?;
        Ok(ProgramUpdate { grid, outputs, notice, processing, chance, max_tries, faces })
    }

    fn schema(_: &mut Vec<std::any::TypeId>) -> u64 {
        payload_schema_leaf("nexus:program_update/4")
    }
}

/// L'onglet craft : l'objet choisi, la quantité, et le plan calculé.
#[derive(Debug, Default)]
pub struct CraftUpdate {
    /// L'objet choisi, en NBT réseau.
    pub selected: Option<Vec<u8>>,
    pub amount: u64,
    /// Où en est le plan (voir `crafting::PlanState`).
    pub status: u8,
    /// Les lignes du plan : (objet, quantité, sorte : 0 pris au stock, 1 fabriqué, 2 manque).
    pub lines: Vec<(Vec<u8>, u64, u8)>,
    /// La RAM du plan, en Mo.
    pub ram: u64,
}

/// Lignes d'un plan ou commandes au plus par paquet.
const MAX_LINES: usize = 256;

impl PayloadCodec for CraftUpdate {
    fn encode(&self, out: &mut PayloadWriter) {
        out.bool(self.selected.is_some());
        if let Some(nbt) = &self.selected {
            out.bytes(nbt, MAX_NBT);
        }
        VarLong(i64::try_from(self.amount).unwrap_or(i64::MAX)).encode(out);
        VarInt(i32::from(self.status)).encode(out);
        out.list(&self.lines, MAX_LINES, |out, (nbt, amount, kind)| {
            out.bytes(nbt, MAX_NBT);
            VarLong(i64::try_from(*amount).unwrap_or(i64::MAX)).encode(out);
            VarInt(i32::from(*kind)).encode(out);
        });
        VarLong(i64::try_from(self.ram).unwrap_or(i64::MAX)).encode(out);
    }

    fn decode(input: &mut PayloadReader<'_>) -> Result<Self, PayloadDecodeError> {
        let selected = if input.bool()? { Some(input.bytes(MAX_NBT)?.to_vec()) } else { None };
        let amount = VarLong::decode(input)?.0.max(0) as u64;
        let status = u8::try_from(VarInt::decode(input)?.0).unwrap_or(0);
        let lines = input.list(MAX_LINES, |input| {
            let nbt = input.bytes(MAX_NBT)?.to_vec();
            let amount = VarLong::decode(input)?.0.max(0) as u64;
            let kind = u8::try_from(VarInt::decode(input)?.0).unwrap_or(0);
            Ok((nbt, amount, kind))
        })?;
        let ram = VarLong::decode(input)?.0.max(0) as u64;
        Ok(CraftUpdate { selected, amount, status, lines, ram })
    }

    fn schema(_: &mut Vec<std::any::TypeId>) -> u64 {
        payload_schema_leaf("nexus:craft_update/1")
    }
}

/// Une commande dans l'onglet état.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderLine {
    pub id: u64,
    pub nbt: Vec<u8>,
    pub amount: u64,
    /// Voir `crafting::order_state`.
    pub state: u8,
    /// Crafts qui restent à faire.
    pub remaining: u64,
}

/// L'onglet état : la réserve d'énergie du réseau, la chaleur de ses baies et ses commandes.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StatusUpdate {
    pub energy: u64,
    /// Chaque baie : sa température en dixièmes de °C, et si elle est en pause.
    pub racks: Vec<(u16, bool)>,
    pub orders: Vec<OrderLine>,
}

impl PayloadCodec for StatusUpdate {
    fn encode(&self, out: &mut PayloadWriter) {
        VarLong(i64::try_from(self.energy).unwrap_or(i64::MAX)).encode(out);
        out.list(&self.racks, MAX_LINES, |out, &(temperature, paused)| {
            VarInt(i32::from(temperature) * 2 + i32::from(paused)).encode(out);
        });
        out.list(&self.orders, MAX_LINES, |out, order| {
            VarLong(order.id as i64).encode(out);
            out.bytes(&order.nbt, MAX_NBT);
            VarLong(i64::try_from(order.amount).unwrap_or(i64::MAX)).encode(out);
            VarInt(i32::from(order.state)).encode(out);
            VarLong(i64::try_from(order.remaining).unwrap_or(i64::MAX)).encode(out);
        });
    }

    fn decode(input: &mut PayloadReader<'_>) -> Result<Self, PayloadDecodeError> {
        let energy = VarLong::decode(input)?.0.max(0) as u64;
        let racks = input.list(MAX_LINES, |input| {
            let packed = VarInt::decode(input)?.0.max(0);
            Ok((u16::try_from(packed / 2).unwrap_or(u16::MAX), packed % 2 == 1))
        })?;
        let orders = input.list(MAX_LINES, |input| {
            let id = VarLong::decode(input)?.0 as u64;
            let nbt = input.bytes(MAX_NBT)?.to_vec();
            let amount = VarLong::decode(input)?.0.max(0) as u64;
            let state = u8::try_from(VarInt::decode(input)?.0).unwrap_or(0);
            let remaining = VarLong::decode(input)?.0.max(0) as u64;
            Ok(OrderLine { id, nbt, amount, state, remaining })
        })?;
        Ok(StatusUpdate { energy, racks, orders })
    }

    fn schema(_: &mut Vec<std::any::TypeId>) -> u64 {
        payload_schema_leaf("nexus:status_update/2")
    }
}

/// Un objet que le réseau partage, pour l'onglet partage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareLine {
    pub nbt: Vec<u8>,
    pub write: bool,
    /// Le plafond, 0 sans plafond.
    pub cap: u64,
}

/// L'onglet partage (spec 11.2) : le propriétaire, le dernier code d'invitation, le message de
/// la dernière action, ce que le réseau partage, les cœurs prêtés, et ses liens déjà écrits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareUpdate {
    pub owner: String,
    pub code: u32,
    pub message: String,
    pub items: Vec<ShareLine>,
    pub cores: u32,
    pub links: Vec<String>,
}

/// Lignes de texte au plus dans un paquet de partage.
const MAX_TEXT: usize = 64;

impl PayloadCodec for ShareUpdate {
    fn encode(&self, out: &mut PayloadWriter) {
        out.string(&self.owner);
        VarInt(self.code as i32).encode(out);
        out.string(&self.message);
        out.list(&self.items, MAX_CELLS, |out, line| {
            out.bytes(&line.nbt, MAX_NBT);
            out.bool(line.write);
            VarLong(i64::try_from(line.cap).unwrap_or(i64::MAX)).encode(out);
        });
        VarInt(self.cores as i32).encode(out);
        out.list(&self.links, MAX_TEXT, |out, line| out.string(line));
    }

    fn decode(input: &mut PayloadReader<'_>) -> Result<Self, PayloadDecodeError> {
        let owner = input.string()?;
        let code = VarInt::decode(input)?.0.max(0) as u32;
        let message = input.string()?;
        let items = input.list(MAX_CELLS, |input| {
            let nbt = input.bytes(MAX_NBT)?.to_vec();
            let write = input.bool()?;
            let cap = VarLong::decode(input)?.0.max(0) as u64;
            Ok(ShareLine { nbt, write, cap })
        })?;
        let cores = VarInt::decode(input)?.0.max(0) as u32;
        let links = input.list(MAX_TEXT, |input| input.string())?;
        Ok(ShareUpdate { owner, code, message, items, cores, links })
    }

    fn schema(_: &mut Vec<std::any::TypeId>) -> u64 {
        payload_schema_leaf("nexus:share_update/1")
    }
}

static SHARE: OnceLock<ToClient<ShareUpdate>> = OnceLock::new();

/// Le canal de l'onglet partage, une fois enregistré.
pub fn share() -> Option<&'static ToClient<ShareUpdate>> {
    SHARE.get()
}

/// Une règle de planificateur, pour son écran.
#[derive(Debug, Default)]
pub struct RuleLine {
    pub trigger: u8,
    pub value: u64,
    pub item: Option<Vec<u8>>,
    pub action: u8,
    pub amount: u64,
}

/// Les règles d'un planificateur.
#[derive(Debug, Default)]
pub struct SchedulerUpdate {
    pub rules: Vec<RuleLine>,
}

impl PayloadCodec for SchedulerUpdate {
    fn encode(&self, out: &mut PayloadWriter) {
        out.list(&self.rules, MAX_CELLS, |out, rule| {
            VarInt(i32::from(rule.trigger)).encode(out);
            VarLong(i64::try_from(rule.value).unwrap_or(i64::MAX)).encode(out);
            out.bool(rule.item.is_some());
            if let Some(nbt) = &rule.item {
                out.bytes(nbt, MAX_NBT);
            }
            VarInt(i32::from(rule.action)).encode(out);
            VarLong(i64::try_from(rule.amount).unwrap_or(i64::MAX)).encode(out);
        });
    }

    fn decode(input: &mut PayloadReader<'_>) -> Result<Self, PayloadDecodeError> {
        let rules = input.list(MAX_CELLS, |input| {
            let trigger = u8::try_from(VarInt::decode(input)?.0).unwrap_or(0);
            let value = VarLong::decode(input)?.0.max(0) as u64;
            let item = if input.bool()? { Some(input.bytes(MAX_NBT)?.to_vec()) } else { None };
            let action = u8::try_from(VarInt::decode(input)?.0).unwrap_or(0);
            let amount = VarLong::decode(input)?.0.max(0) as u64;
            Ok(RuleLine { trigger, value, item, action, amount })
        })?;
        Ok(SchedulerUpdate { rules })
    }

    fn schema(_: &mut Vec<std::any::TypeId>) -> u64 {
        payload_schema_leaf("nexus:scheduler_update/1")
    }
}

static SCHEDULER: OnceLock<ToClient<SchedulerUpdate>> = OnceLock::new();

/// Le canal des règles vers l'écran d'un planificateur, une fois enregistré.
pub fn scheduler() -> Option<&'static ToClient<SchedulerUpdate>> {
    SCHEDULER.get()
}

static CRAFT: OnceLock<ToClient<CraftUpdate>> = OnceLock::new();

/// Le canal de l'onglet craft, une fois enregistré.
pub fn craft() -> Option<&'static ToClient<CraftUpdate>> {
    CRAFT.get()
}

static STATUS: OnceLock<ToClient<StatusUpdate>> = OnceLock::new();

/// Le canal de l'onglet état, une fois enregistré.
pub fn status() -> Option<&'static ToClient<StatusUpdate>> {
    STATUS.get()
}

static PROGRAM: OnceLock<ToClient<ProgramUpdate>> = OnceLock::new();

/// Le canal de la grille de programme vers le terminal, une fois enregistré.
pub fn program() -> Option<&'static ToClient<ProgramUpdate>> {
    PROGRAM.get()
}

static PORT: OnceLock<ToClient<PortUpdate>> = OnceLock::new();

/// Le canal des filtres vers l'écran d'un port, une fois enregistré.
pub fn port() -> Option<&'static ToClient<PortUpdate>> {
    PORT.get()
}

static TERMINAL: OnceLock<ToClient<TerminalUpdate>> = OnceLock::new();

/// Le canal du stock vers le terminal, une fois enregistré.
pub fn terminal() -> Option<&'static ToClient<TerminalUpdate>> {
    TERMINAL.get()
}

pub fn register(
    r: &mut dyn Registrar,
    world: Arc<World>,
    client: Arc<TerminalClient>,
    port_client: Arc<PortClient>,
    scheduler_client: Arc<SchedulerClient>,
) {
    let mut payloads = r.payload_handlers();
    let mut view = payloads.registrar("1");
    // Les actions du smartphone : son menu n'a pas de bloc, donc pas de bouton de menu.
    let _ = view.play_to_server_typed::<PhoneAction>(PayloadId(phone::ACTION_CHANNEL.into()), move |value, cx| {
        let player = cx.player().map_err(|error| format!("{error:?}"))?;
        world.queue_phone_action(player.uuid(), value.action);
        Ok(())
    });
    let token = view.play_to_client_typed::<SchedulerUpdate>(PayloadId("nexus:scheduler_update".into()), move |update, cx| {
        if let Ok(host) = cx.client_host() {
            scheduler_client.apply(host, update);
        }
        Ok(())
    });
    let _ = SCHEDULER.set(token);
    let craft_client = client.clone();
    let token = view.play_to_client_typed::<CraftUpdate>(PayloadId("nexus:craft_update".into()), move |update, cx| {
        if let Ok(host) = cx.client_host() {
            craft_client.apply_craft(host, update);
        }
        Ok(())
    });
    let _ = CRAFT.set(token);
    let status_client = client.clone();
    let token = view.play_to_client_typed::<StatusUpdate>(PayloadId("nexus:status_update".into()), move |update, cx| {
        if let Ok(host) = cx.client_host() {
            status_client.apply_status(host, update);
        }
        Ok(())
    });
    let _ = STATUS.set(token);
    let share_client = client.clone();
    let token = view.play_to_client_typed::<ShareUpdate>(PayloadId("nexus:share_update".into()), move |update, cx| {
        if let Ok(host) = cx.client_host() {
            share_client.apply_share(host, update);
        }
        Ok(())
    });
    let _ = SHARE.set(token);
    let draft_client = client.clone();
    let token = view.play_to_client_typed::<ProgramUpdate>(PayloadId("nexus:program_update".into()), move |update, cx| {
        if let Ok(host) = cx.client_host() {
            draft_client.apply_program(host, update);
        }
        Ok(())
    });
    let _ = PROGRAM.set(token);
    let token = view.play_to_client_typed::<TerminalUpdate>(
        PayloadId("nexus:terminal_update".into()),
        move |update, cx| {
            // Une erreur ici couperait la connexion : un paquet qu'on ne sait pas lire est ignoré.
            match cx.client_host() {
                Ok(host) => client.apply(host, update),
                Err(error) => eprintln!("[nexus] stock reçu hors du client : {error:?}"),
            }
            Ok(())
        },
    );
    let _ = TERMINAL.set(token);
    let token = view.play_to_client_typed::<PortUpdate>(PayloadId("nexus:port_update".into()), move |update, cx| {
        match cx.client_host() {
            Ok(host) => port_client.apply(host, update),
            Err(error) => eprintln!("[nexus] filtres de port reçus hors du client : {error:?}"),
        }
        Ok(())
    });
    let _ = PORT.set(token);
}
