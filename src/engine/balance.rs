//! Valeurs d'équilibrage par défaut (spec, section 13).
//!
//! Chaque champ deviendra une clé de `config/nexus/balance.toml` (voir `docs/conception.md`).

use crate::medium::MediumFamily;
use crate::topology::DeviceKind;

/// Ticks serveur par seconde.
pub const TICKS_PER_SECOND: u64 = 20;

/// Crédits de débit que coûte un objet : 1 Mo pendant 20 ticks (spec 1.4). Un appareil gagne
/// chaque tick un crédit égal à son débit alloué en Mo/s.
pub const ITEM_COST: u64 = TICKS_PER_SECOND;

/// Niveau d'un objet qui en a trois (câble cuivre, support…).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Tier {
    One,
    Two,
    Three,
}

impl Tier {
    pub const ALL: [Tier; 3] = [Tier::One, Tier::Two, Tier::Three];

    pub const fn index(self) -> usize {
        match self {
            Tier::One => 0,
            Tier::Two => 1,
            Tier::Three => 2,
        }
    }

    /// Le niveau suivant, ou `None` au niveau 3.
    pub const fn next(self) -> Option<Tier> {
        match self {
            Tier::One => Some(Tier::Two),
            Tier::Two => Some(Tier::Three),
            Tier::Three => None,
        }
    }

    pub const fn from_number(number: u8) -> Option<Tier> {
        match number {
            1 => Some(Tier::One),
            2 => Some(Tier::Two),
            3 => Some(Tier::Three),
            _ => None,
        }
    }

    pub const fn number(self) -> u8 {
        self.index() as u8 + 1
    }
}

/// Un niveau de câble cuivre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopperTier {
    /// Débit en Mo/s, c'est-à-dire en objets par seconde.
    pub rate: u64,
    /// Longueur max, en blocs de câble depuis l'origine la plus proche.
    pub max_length: u32,
}

/// Un niveau de support.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediumTier {
    /// Capacité en Mo, c'est-à-dire en objets.
    pub capacity: u128,
    /// Nombre max de types différents.
    pub max_types: usize,
}

/// Consommation d'un appareil, en FE par tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Power {
    pub idle: u64,
    pub active: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Balance {
    /// Cuivre niveaux 1 à 3.
    pub copper: [CopperTier; 3],
    /// Supports, par famille (dans l'ordre de [`MediumFamily::ALL`]) puis par niveau.
    pub media: [[MediumTier; 3]; 4],
    /// Emplacements de support du lecteur de bureau.
    pub desktop_drive_slots: usize,
    /// Tampon d'énergie de chaque appareil qui reçoit l'énergie d'un autre mod, en FE. Les
    /// tampons d'un réseau forment sa réserve commune.
    pub energy_buffer: u64,
    pub desktop_drive_power: Power,
    pub pc_power: Power,
    pub rack_power: Power,
}

impl Balance {
    pub fn copper(&self, tier: Tier) -> CopperTier {
        self.copper[tier.index()]
    }

    pub fn medium(&self, family: MediumFamily, tier: Tier) -> MediumTier {
        self.media[family.index()][tier.index()]
    }

    pub fn power(&self, kind: DeviceKind) -> Power {
        match kind {
            DeviceKind::DesktopDrive => self.desktop_drive_power,
            DeviceKind::Pc => self.pc_power,
            DeviceKind::Rack => self.rack_power,
        }
    }

    /// Emplacements de support d'un appareil. La baie reçoit des serveurs au jalon 1 ; d'ici
    /// là, elle n'a pas de support.
    pub fn slots(&self, kind: DeviceKind) -> usize {
        match kind {
            DeviceKind::DesktopDrive => self.desktop_drive_slots,
            DeviceKind::Pc | DeviceKind::Rack => 0,
        }
    }
}

impl Default for Balance {
    fn default() -> Self {
        const fn medium(capacity: u128, max_types: usize) -> MediumTier {
            MediumTier { capacity, max_types }
        }
        const fn copper(rate: u64, max_length: u32) -> CopperTier {
            CopperTier { rate, max_length }
        }
        Balance {
            copper: [copper(10, 16), copper(100, 32), copper(1_024, 64)],
            media: [
                [medium(512, 16), medium(1_024, 16), medium(2_048, 16)],
                [medium(4_096, 32), medium(8_192, 32), medium(16_384, 32)],
                [medium(65_536, 64), medium(262_144, 64), medium(1_048_576, 64)],
                [medium(4_194_304, 128), medium(16_777_216, 128), medium(67_108_864, 128)],
            ],
            desktop_drive_slots: 2,
            energy_buffer: 1_000,
            desktop_drive_power: Power { idle: 1, active: 2 },
            pc_power: Power { idle: 1, active: 2 },
            rack_power: Power { idle: 2, active: 2 },
        }
    }
}
