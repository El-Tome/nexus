//! Les codes de l'onglet craft et de l'onglet état du terminal, partagés par le serveur (qui les
//! envoie) et le client (qui les écrit) : où en est un plan, où en est une commande.

use nexus_engine::{LaunchError, Order, OrderState, PlanOutcome, PlanStatus, Stall};

/// Où en est le plan de l'onglet craft.
pub mod plan_state {
    pub const NONE: u8 = 0;
    pub const COMPUTING: u8 = 1;
    pub const READY: u8 = 2;
    pub const MISSING: u8 = 3;
    pub const TOO_LONG: u8 = 4;
    pub const LAUNCHED: u8 = 5;
    pub const NO_RAM: u8 = 6;
    pub const NO_NETWORK: u8 = 7;
}

/// Une ligne du plan : pris au stock, fabriqué, ou qui manque.
pub mod line_kind {
    pub const FROM_STOCK: u8 = 0;
    pub const MADE: u8 = 1;
    pub const MISSING: u8 = 2;
}

/// Le code d'un plan calculé.
pub fn plan_code(status: &PlanStatus) -> u8 {
    match status {
        PlanStatus::Computing => plan_state::COMPUTING,
        PlanStatus::Done(PlanOutcome::Ready(_)) => plan_state::READY,
        PlanStatus::Done(PlanOutcome::Missing(_)) => plan_state::MISSING,
        PlanStatus::Done(PlanOutcome::TooLong) => plan_state::TOO_LONG,
    }
}

/// Le code d'une commande refusée.
pub fn launch_code(error: LaunchError) -> u8 {
    match error {
        LaunchError::NoRam => plan_state::NO_RAM,
        LaunchError::NoNetwork | LaunchError::Unknown => plan_state::NO_NETWORK,
        LaunchError::StockChanged | LaunchError::Computing => plan_state::COMPUTING,
        LaunchError::NotPossible => plan_state::MISSING,
    }
}

/// La clé de traduction et le texte par défaut d'un état de plan.
pub fn plan_text(code: u8) -> Option<(&'static str, &'static str)> {
    match code {
        plan_state::COMPUTING => Some(("nexus.craft.computing", "Calcul…")),
        plan_state::READY => Some(("nexus.craft.ready", "Prêt")),
        plan_state::MISSING => Some(("nexus.craft.missing", "Il manque")),
        plan_state::TOO_LONG => Some(("nexus.craft.too_long", "Trop long")),
        plan_state::LAUNCHED => Some(("nexus.craft.launched", "Lancé")),
        plan_state::NO_RAM => Some(("nexus.craft.no_ram", "Pas assez de RAM")),
        plan_state::NO_NETWORK => Some(("nexus.craft.no_network", "Hors réseau")),
        _ => None,
    }
}

/// Le code de l'état d'une commande : 0 en cours, 1 livraison, 2 annulée ; 10 et plus, bloquée.
pub fn order_state(order: &Order) -> u8 {
    match (order.state(), order.stall()) {
        (_, Some(Stall::NoFabricator)) => 10,
        (_, Some(Stall::NoProcessor)) => 11,
        (_, Some(Stall::Unpowered)) => 12,
        (_, Some(Stall::NoRoom)) => 13,
        (_, Some(Stall::Waiting)) => 14,
        (_, Some(Stall::NoAutomate)) => 15,
        (_, Some(Stall::Unlucky)) => 16,
        (_, Some(Stall::Overheated)) => 17,
        (OrderState::Running, None) => 0,
        (OrderState::Delivering, None) => 1,
        (OrderState::Cancelled, None) => 2,
    }
}

/// Le code d'une commande bloquée par la malchance : elle attend « continuer ».
pub const UNLUCKY: u8 = 16;

/// La clé de traduction et le texte par défaut d'un état de commande.
pub fn order_text(code: u8) -> (&'static str, &'static str) {
    match code {
        1 => ("nexus.order.delivering", "livraison"),
        2 => ("nexus.order.cancelled", "annulée"),
        10 => ("nexus.order.no_fabricator", "bloquée : pas de fabricateur"),
        11 => ("nexus.order.no_processor", "bloquée : pas de processeur"),
        12 => ("nexus.order.unpowered", "bloquée : sans énergie"),
        13 => ("nexus.order.no_room", "bloquée : stockage plein"),
        14 => ("nexus.order.waiting", "bloquée : en attente"),
        15 => ("nexus.order.no_automate", "bloquée : pas d'automate avec la clé"),
        16 => ("nexus.order.unlucky", "bloquée : malchance"),
        17 => ("nexus.order.overheated", "bloquée : baie en surchauffe"),
        _ => ("nexus.order.running", "en cours"),
    }
}
