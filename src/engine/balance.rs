//! Valeurs d'équilibrage par défaut (spec, section 13).
//!
//! Chaque champ deviendra une clé de `config/nexus/balance.toml` (voir `docs/conception.md`).

use crate::craft::{Processor, RamStick};
use crate::medium::{MediumFamily, SERVER_SLOT_MEDIA};
use crate::topology::DeviceKind;

/// Ticks serveur par seconde.
pub const TICKS_PER_SECOND: u64 = 20;

/// Ko par Mo. La bande passante se configure en Mo/s mais se partage au Ko/s près, pour que
/// beaucoup de machines sur un petit câble reçoivent toutes une part égale (spec 1.4).
pub const KO_PER_MO: u64 = 1_024;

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
    /// Bande passante en Mo/s.
    pub bandwidth: u64,
    /// Longueur max, en blocs de câble depuis l'origine la plus proche.
    pub max_length: u32,
}

/// Un niveau de switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwitchTier {
    /// Brins de son faisceau : autant d'appareils au plus.
    pub ports: u32,
    /// Bande passante interne en Mo/s : ce qui passe par lui ne peut pas la dépasser.
    pub bandwidth: u64,
}

/// Un niveau de support.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediumTier {
    /// Capacité en Mo, c'est-à-dire en objets.
    pub capacity: u128,
    /// Nombre max de types différents.
    pub max_types: usize,
}

/// Ce qu'une machine prend sur le réseau quand elle déplace des objets (spec 1.4). Sa vitesse
/// est la sienne ; la bande passante ne fait que la freiner quand un câble est saturé.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Machine {
    /// Bande passante prise pendant qu'elle travaille, en Mo/s (au moins 1).
    pub bandwidth: u64,
    /// Vitesse à pleine bande passante, en objets par seconde.
    pub speed: u64,
}

/// Un processeur : ses cœurs mènent chacun un lot à la fois (spec 7.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessorTier {
    pub cores: u32,
    /// Lots qu'un cœur envoie par seconde, au plus.
    pub lots_per_second: u32,
    /// Chaleur du processeur quand tous ses cœurs travaillent, en dixièmes de °C (spec 13).
    pub heat: u64,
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
    /// Fibre niveaux 1 et 2, en Mo/s ; pas de longueur max.
    pub fiber: [u64; 2],
    /// Switchs 8, 24 et 48 ports.
    pub switches: [SwitchTier; 3],
    /// Longueur max d'un faisceau, en blocs depuis son switch.
    pub bundle_max_length: u32,
    pub switch_power: Power,
    /// Supports, par famille (dans l'ordre de [`MediumFamily::ALL`]) puis par niveau.
    pub media: [[MediumTier; 3]; 4],
    /// Emplacements de support du lecteur de bureau.
    pub desktop_drive_slots: usize,
    /// Tampon d'énergie de chaque appareil qui reçoit l'énergie d'un autre mod, en FE. Les
    /// tampons d'un réseau forment sa réserve commune.
    pub energy_buffer: u64,
    pub desktop_drive_machine: Machine,
    pub pc_machine: Machine,
    pub desktop_drive_power: Power,
    pub pc_power: Power,
    pub rack_power: Power,
    pub large_rack_power: Power,
    /// Ports d'entrée et de sortie, niveaux 1 à 3.
    pub port_machines: [Machine; 3],
    pub port_power: Power,
    /// Fabricateurs, niveaux 1 à 3 : vitesse en crafts par seconde.
    pub fabricator_machines: [Machine; 3],
    pub fabricator_power: Power,
    pub automate_power: Power,
    pub scheduler_power: Power,
    /// Onduleurs en bloc, niveaux 1 et 2, en FE.
    pub ups_capacity: [u64; 2],
    /// Modules onduleur de baie, niveaux 1 et 2, en FE.
    pub ups_module_capacity: [u64; 2],
    /// Bornes Wi-Fi, niveaux 1 à 3 : portée en blocs.
    pub access_point_range: [u32; 3],
    pub access_point_power: Power,
    /// L'antenne satellite : sans liaison, puis liée (FE par tick).
    pub satellite_power: Power,
    /// Ce que chaque serveur ajoute à sa baie au repos, en FE par tick : stockage (simple ou
    /// avancé), calcul, réseau (spec 13).
    pub server_power: [u64; 3],
    /// En activité, en plus : par support lu ou écrit, par cœur au travail (FE par tick, payés
    /// chaque seconde).
    pub active_medium_power: u64,
    pub active_core_power: u64,
    /// La chaleur (spec 3) : 0 la coupe, 1 l'active.
    pub heat_enabled: u32,
    /// Multiplie la chaleur produite (option « chaleur renforcée »).
    pub heat_multiplier: u32,
    /// Chaleur d'un support actif dans une baie, par famille, en dixièmes de °C.
    pub heat_media: [u64; 4],
    /// Ce qu'une baie dissipe à l'air libre, en dixièmes de °C.
    pub heat_air: u64,
    /// Ce que dissipe chaque module d'échangeur (ventilateur, radiateur, ventirad, pompe,
    /// watercooling), en dixièmes de °C.
    pub cooler_cooling: [u64; 5],
    /// Ce que consomme chaque module d'échangeur, en FE par tick.
    pub cooler_power: [u64; 5],
    /// Processeurs, dans l'ordre de [`Processor::ALL`].
    pub processors: [ProcessorTier; 6],
    /// Barrettes de RAM, en Mo (1 objet = 1 Mo), dans l'ordre de [`RamStick::ALL`].
    pub ram: [u128; 4],
    /// Secondes sans progrès avant qu'une commande passe en « bloqué » (spec 7.6).
    pub order_stall_seconds: u64,
}

impl Balance {
    pub fn copper(&self, tier: Tier) -> CopperTier {
        self.copper[tier.index()]
    }

    /// La fibre n'a que deux niveaux : le troisième vaut le deuxième.
    pub fn fiber(&self, tier: Tier) -> u64 {
        self.fiber[tier.index().min(1)]
    }

    pub fn switch(&self, tier: Tier) -> SwitchTier {
        self.switches[tier.index()]
    }

    pub fn medium(&self, family: MediumFamily, tier: Tier) -> MediumTier {
        self.media[family.index()][tier.index()]
    }

    pub fn processor(&self, processor: Processor) -> ProcessorTier {
        self.processors[processor.index()]
    }

    /// La capacité d'une barrette, en Mo.
    pub fn ram(&self, stick: RamStick) -> u128 {
        self.ram[stick.index()]
    }

    pub fn power(&self, kind: DeviceKind) -> Power {
        match kind {
            DeviceKind::DesktopDrive => self.desktop_drive_power,
            DeviceKind::Pc => self.pc_power,
            DeviceKind::Rack => self.rack_power,
            DeviceKind::LargeRack => self.large_rack_power,
            DeviceKind::CreativeUps => Power { idle: 0, active: 0 },
            DeviceKind::ImportPort(_) | DeviceKind::ExportPort(_) => self.port_power,
            DeviceKind::Switch(_) => self.switch_power,
            DeviceKind::Fabricator(_) => self.fabricator_power,
            DeviceKind::Automate => self.automate_power,
            DeviceKind::Scheduler => self.scheduler_power,
            // L'échangeur consomme selon ses modules : voir `Device::idle_power`.
            DeviceKind::Ups(_) | DeviceKind::Exchanger => Power { idle: 0, active: 0 },
            DeviceKind::AccessPoint(_) => self.access_point_power,
            // L'antenne consomme selon sa liaison : voir `Device::idle_power`.
            DeviceKind::Satellite => Power { idle: 0, active: 0 },
            // Le chargeur ne consomme que ce qu'il met dans la batterie.
            DeviceKind::Charger => Power { idle: 0, active: 0 },
        }
    }

    /// La machine qu'est un appareil, s'il déplace des objets. La baie n'en déplace pas : elle
    /// stocke, et ses serveurs sont lus par les machines du réseau.
    pub fn machine(&self, kind: DeviceKind) -> Option<Machine> {
        match kind {
            DeviceKind::DesktopDrive => Some(self.desktop_drive_machine),
            DeviceKind::Pc => Some(self.pc_machine),
            DeviceKind::Rack | DeviceKind::LargeRack | DeviceKind::CreativeUps | DeviceKind::Switch(_) => None,
            DeviceKind::ImportPort(tier) | DeviceKind::ExportPort(tier) => Some(self.port_machines[tier.index()]),
            DeviceKind::Fabricator(tier) => Some(self.fabricator_machines[tier.index()]),
            // L'automate ne déplace pas d'objets sur le réseau : il sert une machine voisine.
            DeviceKind::Automate | DeviceKind::Scheduler | DeviceKind::Ups(_) | DeviceKind::Exchanger => None,
            // Le smartphone travaille par la borne, à la cadence d'un PC (spec 10).
            DeviceKind::AccessPoint(_) => Some(self.pc_machine),
            DeviceKind::Satellite | DeviceKind::Charger => None,
        }
    }

    /// Les supports qu'un appareil accepte : le lecteur de bureau prend disquettes et CD (spec 6) ;
    /// disques durs et SSD demandent un serveur de stockage, dans une baie.
    pub fn accepts(&self, kind: DeviceKind, family: MediumFamily) -> bool {
        match kind {
            DeviceKind::DesktopDrive => matches!(family, MediumFamily::Floppy | MediumFamily::Cd),
            DeviceKind::Rack | DeviceKind::LargeRack => true,
            DeviceKind::Pc
            | DeviceKind::CreativeUps
            | DeviceKind::ImportPort(_)
            | DeviceKind::ExportPort(_)
            | DeviceKind::Switch(_)
            | DeviceKind::Fabricator(_)
            | DeviceKind::Automate
            | DeviceKind::Scheduler
            | DeviceKind::Ups(_)
            | DeviceKind::Exchanger
            | DeviceKind::AccessPoint(_)
            | DeviceKind::Satellite
            | DeviceKind::Charger => false,
        }
    }

    /// Emplacements de serveur d'une baie (spec 6).
    pub fn rack_servers(&self, kind: DeviceKind) -> usize {
        match kind {
            DeviceKind::Rack => 4,
            DeviceKind::LargeRack => 8,
            DeviceKind::DesktopDrive
            | DeviceKind::Pc
            | DeviceKind::CreativeUps
            | DeviceKind::ImportPort(_)
            | DeviceKind::ExportPort(_)
            | DeviceKind::Switch(_)
            | DeviceKind::Fabricator(_)
            | DeviceKind::Automate
            | DeviceKind::Scheduler
            | DeviceKind::Ups(_)
            | DeviceKind::Exchanger
            | DeviceKind::AccessPoint(_)
            | DeviceKind::Satellite
            | DeviceKind::Charger => 0,
        }
    }

    /// Emplacements de support d'un appareil. Ceux d'une baie appartiennent à ses serveurs :
    /// [`SERVER_SLOT_MEDIA`] par emplacement de serveur, utilisables selon le serveur posé.
    pub fn slots(&self, kind: DeviceKind) -> usize {
        match kind {
            DeviceKind::DesktopDrive => self.desktop_drive_slots,
            DeviceKind::Pc
            | DeviceKind::CreativeUps
            | DeviceKind::ImportPort(_)
            | DeviceKind::ExportPort(_)
            | DeviceKind::Switch(_)
            | DeviceKind::Fabricator(_)
            | DeviceKind::Automate
            | DeviceKind::Scheduler
            | DeviceKind::Ups(_)
            | DeviceKind::Exchanger
            | DeviceKind::AccessPoint(_)
            | DeviceKind::Satellite
            | DeviceKind::Charger => 0,
            DeviceKind::Rack | DeviceKind::LargeRack => self.rack_servers(kind) * SERVER_SLOT_MEDIA,
        }
    }
}

impl Default for Balance {
    fn default() -> Self {
        const fn medium(capacity: u128, max_types: usize) -> MediumTier {
            MediumTier { capacity, max_types }
        }
        const fn copper(bandwidth: u64, max_length: u32) -> CopperTier {
            CopperTier { bandwidth, max_length }
        }
        Balance {
            copper: [copper(10, 16), copper(100, 32), copper(1_024, 64)],
            fiber: [10 * 1_024, 100 * 1_024],
            switches: [
                SwitchTier { ports: 8, bandwidth: 1_024 },
                SwitchTier { ports: 24, bandwidth: 10 * 1_024 },
                SwitchTier { ports: 48, bandwidth: 100 * 1_024 },
            ],
            bundle_max_length: 64,
            switch_power: Power { idle: 2, active: 2 },
            media: [
                [medium(512, 16), medium(1_024, 16), medium(2_048, 16)],
                [medium(4_096, 32), medium(8_192, 32), medium(16_384, 32)],
                [medium(65_536, 64), medium(262_144, 64), medium(1_048_576, 64)],
                [medium(4_194_304, 128), medium(16_777_216, 128), medium(67_108_864, 128)],
            ],
            desktop_drive_slots: 2,
            energy_buffer: 1_000,
            desktop_drive_machine: Machine { bandwidth: 2, speed: 10 },
            pc_machine: Machine { bandwidth: 8, speed: 64 },
            desktop_drive_power: Power { idle: 1, active: 2 },
            pc_power: Power { idle: 1, active: 2 },
            rack_power: Power { idle: 2, active: 2 },
            large_rack_power: Power { idle: 3, active: 3 },
            port_machines: [
                Machine { bandwidth: 4, speed: 32 },
                Machine { bandwidth: 16, speed: 128 },
                Machine { bandwidth: 64, speed: 512 },
            ],
            port_power: Power { idle: 0, active: 4 },
            fabricator_machines: [
                Machine { bandwidth: 2, speed: 1 },
                Machine { bandwidth: 8, speed: 4 },
                Machine { bandwidth: 32, speed: 16 },
            ],
            fabricator_power: Power { idle: 0, active: 16 },
            automate_power: Power { idle: 0, active: 2 },
            scheduler_power: Power { idle: 1, active: 1 },
            ups_capacity: [100_000, 1_000_000],
            ups_module_capacity: [50_000, 500_000],
            access_point_range: [32, 64, 128],
            access_point_power: Power { idle: 4, active: 4 },
            satellite_power: Power { idle: 0, active: 128 },
            server_power: [2, 4, 8],
            active_medium_power: 1,
            active_core_power: 1,
            heat_enabled: 1,
            heat_multiplier: 1,
            heat_media: [0, 0, 10, 5],
            heat_air: 200,
            cooler_cooling: [200, 400, 600, 0, 1_500],
            cooler_power: [1, 1, 1, 1, 4],
            processors: [
                ProcessorTier { cores: 2, lots_per_second: 1, heat: 20 },
                ProcessorTier { cores: 4, lots_per_second: 2, heat: 40 },
                ProcessorTier { cores: 8, lots_per_second: 2, heat: 80 },
                ProcessorTier { cores: 16, lots_per_second: 4, heat: 160 },
                ProcessorTier { cores: 64, lots_per_second: 4, heat: 480 },
                ProcessorTier { cores: 256, lots_per_second: 8, heat: 1_600 },
            ],
            ram: [512, 2_048, 8_192, 32_768],
            order_stall_seconds: 30,
        }
    }
}
