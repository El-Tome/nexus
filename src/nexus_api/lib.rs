//! `nexus-api` 1.0 : ce que Nexus offre aux autres mods natifs d'Horizon.
//!
//! Chaque appareil Nexus (PC, lecteur, baie, port, fabricateur, automate, planificateur,
//! onduleur, échangeur, borne Wi-Fi, switch) répond à la capacité [`NETWORK`] : par elle, un
//! autre mod lit le stock du réseau de l'appareil, y range et en sort des objets, et lance des
//! commandes d'autocraft.
//!
//! ```ignore
//! use nexus_api::{NETWORK, NexusNetwork};
//! if let Some(network) = level.capability(host, &NETWORK, pos, None) {
//!     let stone = network.amount(host, &stone);
//!     let taken = network.extract(host, &stone, 64)?;
//! }
//! ```
//!
//! Garanties :
//! - Rien ne se crée ni ne se perd : [`NexusNetwork::insert`] renvoie ce que le réseau a pris (le
//!   reste est toujours à l'appelant), [`NexusNetwork::extract`] ce qu'il a donné (l'appelant le
//!   possède désormais).
//! - Ces écritures sont immédiates et ne suivent pas les transactions d'Horizon : une
//!   transaction annulée ne les défait pas. Elles sont donc refusées
//!   ([`ApiError::InTransaction`]) quand une transaction est ouverte. Ordre conseillé : sortir
//!   les objets de chez soi (transaction validée), les ranger dans Nexus, reprendre le reste.
//! - Le stock vu compte ce que les amis du réseau partagent (spec 11.2).
//!
//! Les machines des autres mods n'ont besoin d'aucun code pour servir Nexus : tout bloc qui
//! expose `ITEMS` se branche sur un port ou un automate.

use mod_api::{CapabilityKey, ItemResource, ServerHost};

/// La version de l'interface : majeure, mineure. Une mineure n'ajoute que des méthodes avec un
/// comportement par défaut.
pub const VERSION: (u16, u16) = (1, 0);

/// Le réseau d'un appareil Nexus.
pub const NETWORK: CapabilityKey<dyn NexusNetwork> = CapabilityKey::new("nexus:network");

/// Pourquoi une opération est refusée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApiError {
    /// L'appareil n'est plus là, ou n'est relié à aucun réseau.
    NoNetwork,
    /// Le réseau est sans énergie.
    Unpowered,
    /// Une transaction d'Horizon est ouverte (voir les garanties).
    InTransaction,
    /// L'objet n'a pas d'identité durable (une pile vide).
    InvalidItem,
    /// Aucun programme du réseau ne fabrique cet objet.
    NotCraftable,
    /// Il manque des ingrédients.
    Missing,
    /// Pas de serveur de calcul, ou pas assez de RAM libre.
    NoCompute,
    /// Le plan était trop long à calculer.
    TooLong,
}

/// Où en est une commande.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderState {
    /// Ses lots tournent.
    Running,
    /// Tout est fait : elle range ses produits.
    Delivering,
    /// Annulée : elle rend ce qu'elle garde.
    Cancelled,
    /// Bloquée (sans énergie, sans machine, malchance…), en attente.
    Stalled,
}

/// Une commande d'autocraft.
#[derive(Clone, Debug, PartialEq)]
pub struct OrderView {
    pub id: u64,
    pub target: ItemResource,
    pub amount: u128,
    pub state: OrderState,
    /// Les crafts qui restent à faire.
    pub remaining: u128,
}

/// Le réseau d'un appareil Nexus, vu d'un autre mod. Toutes les méthodes sont côté serveur.
pub trait NexusNetwork {
    /// L'identifiant du réseau, stable d'une session à l'autre ; `None` sans baie ni PC.
    fn network_id(&self, host: &mut dyn ServerHost) -> Option<u64>;

    /// La réserve d'énergie du réseau, en FE.
    fn energy(&self, host: &mut dyn ServerHost) -> u64;

    /// Tout le stock : chaque objet, avec sa quantité.
    fn stock(&self, host: &mut dyn ServerHost) -> Vec<(ItemResource, u128)>;

    /// La quantité d'un objet.
    fn amount(&self, host: &mut dyn ServerHost, resource: &ItemResource) -> u128;

    /// Range jusqu'à `amount` objets ; renvoie ce que le réseau a pris.
    fn insert(&self, host: &mut dyn ServerHost, resource: &ItemResource, amount: u128) -> Result<u128, ApiError>;

    /// Sort jusqu'à `amount` objets ; renvoie ce que le réseau a donné.
    fn extract(&self, host: &mut dyn ServerHost, resource: &ItemResource, amount: u128) -> Result<u128, ApiError>;

    /// Ce que le réseau sait fabriquer.
    fn craftable(&self, host: &mut dyn ServerHost) -> Vec<ItemResource>;

    /// Calcule le plan et lance une commande ; renvoie son numéro.
    fn request_craft(&self, host: &mut dyn ServerHost, resource: &ItemResource, amount: u128) -> Result<u64, ApiError>;

    /// Une commande du réseau ; `None` quand elle est finie (ou inconnue).
    fn order(&self, host: &mut dyn ServerHost, id: u64) -> Option<OrderView>;

    /// Annule une commande du réseau : ce qu'elle garde revient au stock.
    fn cancel_order(&self, host: &mut dyn ServerHost, id: u64) -> bool;
}
