//! Moteur de Nexus : la logique du réseau, sans rien du jeu.
//!
//! Ce crate ne dépend pas d'Horizon. Il reçoit des positions, des appareils et des quantités, et
//! calcule le réseau, la bande passante, le stockage et l'énergie. Le crate racine du mod lui
//! transmet les événements du monde et applique ses décisions. Règles : `docs/spec.md` ;
//! architecture : `docs/conception.md`.
//!
//! Garantie centrale : un objet ne bouge que par un déplacement atomique (retrait puis dépôt de la
//! même quantité dans le même appel, sur le thread de tick). Rien n'est donc jamais dupliqué ni
//! perdu, et les tests le vérifient sur des séquences aléatoires.

pub mod balance;
pub mod config;
pub mod craft;
pub mod engine;
pub mod flow;
mod index;
pub mod medium;
pub mod port;
pub mod resource;
pub mod state;
pub mod topology;
mod worker;

pub use balance::{Balance, KO_PER_MO, Machine, ProcessorTier, SwitchTier, TICKS_PER_SECOND, Tier};
pub use config::{Entry, Parsed, Value, parse_json, parse_toml};
pub use craft::{
    COMPUTE_PARTS, COMPUTE_PROCESSORS, COMPUTE_RAM, Part, Plan, PlanBudget, PlanOutcome, Processor, Program, ProgramKind,
    RamStick, Step, plan, CERTAIN, MAX_TRIES_FACTOR,
};
pub use engine::{
    Bandwidth, Blocked, CREATIVE_ENERGY, Crafted, Device, Direction, Engine, ExternalId, Externals, FABRICATOR_PROGRAMS,
    LaunchError, Order, OrderId, OrderState, OrderStep, PlaceError, PlanId, PlanStatus, RemovedDevice, RemovedServer,
    SavedMachineLot, Slot, Stall, NoRemote, RemoteStock, StockCursor, TickReport, Transfer, TransferId, AutomateConfig, Rule, RuleAction,
    SCHEDULER_RULES, Scheduler, Trigger, Cooler, EXCHANGER_MODULES, PAUSE_AT, RESUME_BELOW, ROOM_TEMPERATURE, RackHeat,
    SLOW_FROM, cooling, ItemShare, JOURNAL_LINES, Link, LinkError, LinkId, ShareEntry, ShareEvent, Shares,
};
pub use medium::{Medium, MediumFamily, ServerKind, SERVER_SLOT_MEDIA};
pub use port::{FilterRule, MatchMode, Port, PortFilter, Side, FILTER_CELLS};
pub use resource::{Interner, ResourceKey};
pub use state::{EngineState, SavedDevice, SavedMedium, SavedOrder, SavedPort, SavedStep, StateError};
pub use topology::{BundleView, CableKind, DeviceId, DeviceKind, Network, NetworkId, Node, Pos, Topology};
pub use worker::{Compute, WorkerTimes};
