//! L'équilibrage en texte (conception, « Configuration ») : le fichier `config/nexus/balance.toml`,
//! puis les fichiers JSON des data packs par-dessus.
//!
//! Les deux formats donnent la même chose : des clés à points (`copper.tier_1.bandwidth`) et des
//! entiers. Une clé inconnue, une valeur hors bornes ou une ligne illisible donnent un
//! avertissement et sont ignorées ; le reste s'applique. Seule une partie de TOML est lue (tables,
//! clés à points, tables en ligne, entiers) ; le reste est reconnu pour être signalé.

use std::collections::HashSet;

use crate::balance::{Balance, Machine, Power, Tier};
use crate::craft::{Processor, RamStick};
use crate::engine::Cooler;
use crate::medium::MediumFamily;

/// Une valeur lue dans un fichier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Integer(i128),
    /// Une valeur d'un autre type, nommé pour l'avertissement : aucune clé n'en prend.
    Other(&'static str),
}

/// Une valeur et sa clé complète.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub value: Value,
    /// Sa ligne dans le fichier, à partir de 1.
    pub line: usize,
}

/// Ce qu'un fichier a donné : ses valeurs dans l'ordre, et ce qui n'a pas pu être lu.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    pub entries: Vec<Entry>,
    pub warnings: Vec<String>,
}

// --- Les clés -------------------------------------------------------------------------------------

/// Un champ de [`Balance`], vu comme un entier.
enum Number<'a> {
    U32(&'a mut u32),
    U64(&'a mut u64),
    U128(&'a mut u128),
    Usize(&'a mut usize),
}

impl Number<'_> {
    fn get(&self) -> u128 {
        match self {
            Number::U32(value) => u128::from(**value),
            Number::U64(value) => u128::from(**value),
            Number::U128(value) => **value,
            Number::Usize(value) => **value as u128,
        }
    }

    fn max(&self) -> u128 {
        match self {
            Number::U32(_) => u128::from(u32::MAX),
            Number::U64(_) => u128::from(u64::MAX),
            Number::U128(_) => u128::MAX,
            Number::Usize(_) => usize::MAX as u128,
        }
    }

    /// `value` est déjà dans les bornes.
    fn set(&mut self, value: u128) {
        match self {
            Number::U32(slot) => **slot = value as u32,
            Number::U64(slot) => **slot = value as u64,
            Number::U128(slot) => **slot = value,
            Number::Usize(slot) => **slot = value as usize,
        }
    }
}

struct Field<'a> {
    key: String,
    number: Number<'a>,
    min: u128,
}

fn tier_key(tier: Tier) -> String {
    format!("tier_{}", tier.number())
}

fn family_key(family: MediumFamily) -> &'static str {
    match family {
        MediumFamily::Floppy => "floppy",
        MediumFamily::Cd => "cd",
        MediumFamily::HardDrive => "hard_drive",
        MediumFamily::Ssd => "ssd",
    }
}

fn processor_key(processor: Processor) -> &'static str {
    match processor {
        Processor::Basic => "basic",
        Processor::Standard => "standard",
        Processor::Advanced => "advanced",
        Processor::Pro => "pro",
        Processor::Server => "server",
        Processor::Endgame => "endgame",
    }
}

fn cooler_key(cooler: Cooler) -> &'static str {
    match cooler {
        Cooler::Fan => "fan",
        Cooler::Radiator => "radiator",
        Cooler::CpuCooler => "cpu_cooler",
        Cooler::Pump => "pump",
        Cooler::Watercooling => "watercooling",
    }
}

fn ram_key(stick: RamStick) -> &'static str {
    match stick {
        RamStick::Mb512 => "mb_512",
        RamStick::Gb2 => "gb_2",
        RamStick::Gb8 => "gb_8",
        RamStick::Gb32 => "gb_32",
    }
}

/// Le commentaire de chaque groupe de clés, dans le fichier par défaut.
const SECTIONS: &[(&str, &str)] = &[
    ("copper", "Câble cuivre : bande passante en Mo/s, longueur max en blocs depuis l'origine la plus proche."),
    ("fiber", "Fibre : bande passante en Mo/s, sans longueur max."),
    (
        "switch",
        "Switchs : brins de leur faisceau (un appareil par brin) et bande passante interne en Mo/s ;\n# leur consommation en FE par tick.",
    ),
    ("bundle", "Faisceau : longueur max en blocs depuis son switch."),
    ("media", "Supports : capacité en objets (1 objet = 1 Mo) et nombre max de types différents."),
    (
        "desktop_drive",
        "Lecteur de bureau : bande passante prise quand il travaille (Mo/s), vitesse (objets/s),\n# consommation en veille et au travail (FE par tick).",
    ),
    ("pc", "PC de bureau : comme le lecteur de bureau."),
    ("rack", "Baie : consommation en FE par tick."),
    ("large_rack", "Grande baie : consommation en FE par tick."),
    ("port", "Ports d'entrée et de sortie : bande passante et vitesse par niveau, puis leur consommation."),
    (
        "fabricator",
        "Fabricateurs : bande passante prise quand ils travaillent (Mo/s) et vitesse en crafts par\n# seconde, par niveau, puis leur consommation.",
    ),
    ("automate", "Automates : consommation en veille et au travail (FE par tick)."),
    ("scheduler", "Planificateur : consommation en FE par tick."),
    ("ups", "Onduleurs en bloc : leur réserve en FE, par niveau."),
    ("ups_module", "Modules onduleur de baie : la réserve qu'ils ajoutent à leur baie, en FE, par niveau."),
    ("access_point", "Bornes Wi-Fi : portée en blocs par niveau, consommation en FE par tick."),
    ("satellite", "Antenne satellite : consommation sans liaison (idle) et liée (active), en FE par tick."),
    ("server", "Serveurs : ce que chacun ajoute à sa baie au repos (FE par tick), et en activité par support actif et par cœur au travail."),
    ("heat", "Chaleur des baies (spec 3), en dixièmes de °C : enabled (0 ou 1), multiplier, chaleur d'un support actif par famille, dissipation à l'air libre."),
    ("exchanger", "Modules d'échangeur : ce qu'ils dissipent (dixièmes de °C) et consomment (FE par tick)."),
    ("processor", "Processeurs des serveurs de calcul : cœurs, lots qu’un cœur envoie par seconde, chaleur à pleine charge (dixièmes de °C)."),
    ("ram", "Barrettes de RAM : capacité en Mo (1 objet en cours de commande = 1 Mo)."),
    ("order", "Commandes : secondes sans progrès avant qu'une commande passe en « bloqué »."),
    ("energy", "Tampon d'énergie de chaque appareil, en FE : les tampons d'un réseau forment sa réserve."),
];

const HEADER: &str = "\
# Équilibrage de Nexus. Les valeurs par défaut sont celles de docs/spec.md, section 13.
#
# Pour changer une valeur, retirez le « # » au début de sa ligne. Une ligne laissée en
# commentaire suit la valeur par défaut du mod, même si elle change dans une version suivante.
# Ce fichier est relu dès qu'il est enregistré, sans redémarrer.
#
# Unités : bande passante en Mo/s (1 objet = 1 Mo), longueurs en blocs, capacités en objets,
# vitesses en objets par seconde, énergie en FE, consommation en FE par tick.
#
# Un data pack peut changer les mêmes clés, par-dessus ce fichier : un fichier JSON dans
# data/<espace de noms>/nexus/balance/, par exemple
#   {\"copper\": {\"tier_1\": {\"bandwidth\": 20}}}
";

fn field(key: String, number: Number<'_>, min: u128) -> Field<'_> {
    Field { key, number, min }
}

fn power<'a>(prefix: &str, power: &'a mut Power) -> [Field<'a>; 2] {
    [
        field(format!("{prefix}.power.idle"), Number::U64(&mut power.idle), 0),
        field(format!("{prefix}.power.active"), Number::U64(&mut power.active), 0),
    ]
}

fn machine<'a>(prefix: &str, machine: &'a mut Machine) -> [Field<'a>; 2] {
    [
        field(format!("{prefix}.bandwidth"), Number::U64(&mut machine.bandwidth), 1),
        field(format!("{prefix}.speed"), Number::U64(&mut machine.speed), 1),
    ]
}

impl Balance {
    /// Chaque valeur réglable, avec sa clé et son minimum. Le nombre d'emplacements du lecteur de
    /// bureau n'en fait pas partie : il fixe la forme des appareils déjà posés.
    fn fields(&mut self) -> Vec<Field<'_>> {
        let Balance {
            copper,
            fiber,
            switches,
            bundle_max_length,
            switch_power,
            media,
            desktop_drive_slots: _,
            energy_buffer,
            desktop_drive_machine,
            pc_machine,
            desktop_drive_power,
            pc_power,
            rack_power,
            large_rack_power,
            port_machines,
            port_power,
            fabricator_machines,
            fabricator_power,
            automate_power,
            scheduler_power,
            ups_capacity,
            ups_module_capacity,
            access_point_range,
            access_point_power,
            satellite_power,
            server_power,
            active_medium_power,
            active_core_power,
            heat_enabled,
            heat_multiplier,
            heat_media,
            heat_air,
            cooler_cooling,
            cooler_power,
            processors,
            ram,
            order_stall_seconds,
        } = self;
        let mut fields = Vec::new();
        for (tier, copper) in Tier::ALL.into_iter().zip(copper) {
            fields.push(field(format!("copper.{}.bandwidth", tier_key(tier)), Number::U64(&mut copper.bandwidth), 1));
            fields.push(field(format!("copper.{}.max_length", tier_key(tier)), Number::U32(&mut copper.max_length), 1));
        }
        for (tier, bandwidth) in Tier::ALL.into_iter().zip(fiber) {
            fields.push(field(format!("fiber.{}.bandwidth", tier_key(tier)), Number::U64(bandwidth), 1));
        }
        for (tier, switch) in Tier::ALL.into_iter().zip(switches) {
            fields.push(field(format!("switch.{}.ports", tier_key(tier)), Number::U32(&mut switch.ports), 0));
            fields.push(field(format!("switch.{}.bandwidth", tier_key(tier)), Number::U64(&mut switch.bandwidth), 1));
        }
        fields.extend(power("switch", switch_power));
        fields.push(field("bundle.max_length".into(), Number::U32(bundle_max_length), 1));
        for (family, tiers) in MediumFamily::ALL.into_iter().zip(media) {
            for (tier, medium) in Tier::ALL.into_iter().zip(tiers) {
                let prefix = format!("media.{}.{}", family_key(family), tier_key(tier));
                fields.push(field(format!("{prefix}.capacity"), Number::U128(&mut medium.capacity), 1));
                fields.push(field(format!("{prefix}.max_types"), Number::Usize(&mut medium.max_types), 1));
            }
        }
        fields.extend(machine("desktop_drive", desktop_drive_machine));
        fields.extend(power("desktop_drive", desktop_drive_power));
        fields.extend(machine("pc", pc_machine));
        fields.extend(power("pc", pc_power));
        fields.extend(power("rack", rack_power));
        fields.extend(power("large_rack", large_rack_power));
        for (tier, port) in Tier::ALL.into_iter().zip(port_machines) {
            fields.extend(machine(&format!("port.{}", tier_key(tier)), port));
        }
        fields.extend(power("port", port_power));
        for (tier, fabricator) in Tier::ALL.into_iter().zip(fabricator_machines) {
            fields.extend(machine(&format!("fabricator.{}", tier_key(tier)), fabricator));
        }
        fields.extend(power("fabricator", fabricator_power));
        fields.extend(power("automate", automate_power));
        fields.extend(power("scheduler", scheduler_power));
        for (tier, capacity) in Tier::ALL.into_iter().zip(ups_capacity) {
            fields.push(field(format!("ups.{}.capacity", tier_key(tier)), Number::U64(capacity), 1));
        }
        for (tier, capacity) in Tier::ALL.into_iter().zip(ups_module_capacity) {
            fields.push(field(format!("ups_module.{}.capacity", tier_key(tier)), Number::U64(capacity), 1));
        }
        for (processor, tier) in Processor::ALL.into_iter().zip(processors) {
            let prefix = format!("processor.{}", processor_key(processor));
            fields.push(field(format!("{prefix}.cores"), Number::U32(&mut tier.cores), 1));
            fields.push(field(format!("{prefix}.lots_per_second"), Number::U32(&mut tier.lots_per_second), 1));
            fields.push(field(format!("{prefix}.heat"), Number::U64(&mut tier.heat), 0));
        }
        for (tier, range) in Tier::ALL.into_iter().zip(access_point_range) {
            fields.push(field(format!("access_point.{}.range", tier_key(tier)), Number::U32(range), 1));
        }
        fields.extend(power("access_point", access_point_power));
        fields.extend(power("satellite", satellite_power));
        for (name, power) in ["storage", "compute", "network"].into_iter().zip(server_power) {
            fields.push(field(format!("server.{name}.power"), Number::U64(power), 0));
        }
        fields.push(field("server.active_medium.power".into(), Number::U64(active_medium_power), 0));
        fields.push(field("server.active_core.power".into(), Number::U64(active_core_power), 0));
        fields.push(field("heat.enabled".into(), Number::U32(heat_enabled), 0));
        fields.push(field("heat.multiplier".into(), Number::U32(heat_multiplier), 0));
        for (family, heat) in MediumFamily::ALL.into_iter().zip(heat_media) {
            fields.push(field(format!("heat.media.{}", family_key(family)), Number::U64(heat), 0));
        }
        fields.push(field("heat.air".into(), Number::U64(heat_air), 0));
        for ((cooler, cooling), power) in Cooler::ALL.into_iter().zip(cooler_cooling).zip(cooler_power) {
            fields.push(field(format!("exchanger.{}.cooling", cooler_key(cooler)), Number::U64(cooling), 0));
            fields.push(field(format!("exchanger.{}.power", cooler_key(cooler)), Number::U64(power), 0));
        }
        for (stick, capacity) in RamStick::ALL.into_iter().zip(ram) {
            fields.push(field(format!("ram.{}.capacity", ram_key(stick)), Number::U128(capacity), 1));
        }
        fields.push(field("order.stall_seconds".into(), Number::U64(order_stall_seconds), 1));
        fields.push(field("energy.buffer".into(), Number::U64(energy_buffer), 1));
        fields
    }

    /// Toutes les clés réglables, dans l'ordre du fichier.
    pub fn keys() -> Vec<String> {
        Balance::default().fields().into_iter().map(|field| field.key).collect()
    }

    /// Chaque clé réglable et sa valeur, dans l'ordre du fichier.
    pub fn values(&self) -> Vec<(String, u128)> {
        self.clone().fields().into_iter().map(|field| (field.key, field.number.get())).collect()
    }

    /// Les clés dont la valeur diffère entre `self` et `other` : (clé, ici, là).
    pub fn differences(&self, other: &Balance) -> Vec<(String, u128, u128)> {
        self.values()
            .into_iter()
            .zip(other.values())
            .filter(|((_, mine), (_, theirs))| mine != theirs)
            .map(|((key, mine), (_, theirs))| (key, mine, theirs))
            .collect()
    }

    /// Applique des valeurs lues, dans l'ordre : la dernière donnée pour une clé l'emporte.
    /// Renvoie un avertissement par valeur refusée.
    pub fn apply(&mut self, entries: &[Entry]) -> Vec<String> {
        let mut fields = self.fields();
        let mut warnings = Vec::new();
        for entry in entries {
            let key = &entry.key;
            let mut warn = |message: String| warnings.push(format!("ligne {} : {key} : {message}", entry.line));
            let Some(field) = fields.iter_mut().find(|field| field.key == *key) else {
                warn("clé inconnue".into());
                continue;
            };
            let number = match entry.value {
                Value::Integer(number) => number,
                Value::Other(kind) => {
                    warn(format!("un entier est attendu, pas {kind}"));
                    continue;
                }
            };
            let max = field.number.max();
            match u128::try_from(number) {
                Ok(number) if number >= field.min && number <= max => field.number.set(number),
                Ok(number) if number > max => warn(format!("{number} dépasse le maximum, {max}")),
                _ => warn(format!("{number} est sous le minimum, {}", field.min)),
            }
        }
        warnings
    }

    /// Le fichier `balance.toml` écrit quand il manque : chaque clé avec la valeur de `self`, en
    /// commentaire.
    pub fn to_toml(&self) -> String {
        let mut copy = self.clone();
        let mut out = String::from(HEADER);
        let (mut section, mut table) = (String::new(), String::new());
        for field in copy.fields() {
            let (path, name) = field.key.rsplit_once('.').expect("clé à points");
            let top = field.key.split('.').next().expect("clé non vide");
            if top != section {
                out.push('\n');
                if let Some((_, comment)) = SECTIONS.iter().find(|(key, _)| *key == top) {
                    out.push_str(&format!("# {comment}\n"));
                }
                top.clone_into(&mut section);
            } else if path != table {
                out.push('\n');
            }
            if path != table {
                out.push_str(&format!("[{path}]\n"));
                path.clone_into(&mut table);
            }
            out.push_str(&format!("# {name} = {}\n", grouped(field.number.get())));
        }
        out
    }
}

/// Un entier avec des `_` par milliers à partir de 10 000, comme TOML le permet.
fn grouped(value: u128) -> String {
    let digits = value.to_string();
    if digits.len() <= 4 {
        return digits;
    }
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push('_');
        }
        out.push(digit);
    }
    out
}

// --- TOML -----------------------------------------------------------------------------------------

/// Lit un fichier TOML. Une ligne illisible est signalée et sautée.
pub fn parse_toml(text: &str) -> Parsed {
    let mut parsed = Parsed::default();
    let mut seen = HashSet::new();
    // `None` dans une table qui n'est pas lue (tableau de tables, en-tête illisible).
    let mut table: Option<String> = Some(String::new());
    let mut lines = text.lines().enumerate();
    while let Some((index, raw)) = lines.next() {
        let line_number = index + 1;
        let mut warn = |message: &str| parsed.warnings.push(format!("ligne {line_number} : {message}"));
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("[[") {
            warn("les tableaux de tables ne sont pas lus");
            table = None;
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            table = header.strip_suffix(']').and_then(parse_key);
            if table.is_none() {
                warn("en-tête de table illisible");
            }
            continue;
        }
        let Some((key, value)) = split_assignment(line) else {
            warn("« clé = valeur » attendu");
            continue;
        };
        let Some(key) = parse_key(key) else {
            warn("clé illisible");
            continue;
        };
        let mut value = value.trim().to_owned();
        // Un tableau sur plusieurs lignes : jusqu'au crochet qui le ferme.
        while value.starts_with('[') && !brackets_closed(&value) {
            let Some((_, more)) = lines.next() else { break };
            value.push(' ');
            value.push_str(strip_comment(more).trim());
        }
        let Some(prefix) = &table else { continue };
        let mut cursor = Cursor { text: &value, at: 0 };
        let mut values = Vec::new();
        let read = cursor.toml_value(String::new(), &mut values, 0).and_then(|()| {
            cursor.skip_spaces();
            if cursor.at < value.len() { Err("texte en trop après la valeur".into()) } else { Ok(()) }
        });
        if let Err(message) = read {
            warn(&message);
            continue;
        }
        for (suffix, value) in values {
            let key = [prefix.as_str(), key.as_str(), suffix.as_str()]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(".");
            if !seen.insert(key.clone()) {
                warn(&format!("{key} est déjà donnée plus haut : la dernière valeur l'emporte"));
            }
            parsed.entries.push(Entry { key, value, line: line_number });
        }
    }
    parsed
}

/// La ligne sans son commentaire (un `#` hors d'un texte entre guillemets).
fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (index, c) in line.char_indices() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' => return &line[..index],
            None => {}
        }
    }
    line
}

/// `clé = valeur`, au premier `=` hors guillemets.
fn split_assignment(line: &str) -> Option<(&str, &str)> {
    let mut quote = None;
    for (index, c) in line.char_indices() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '=' => return Some((&line[..index], &line[index + 1..])),
            None => {}
        }
    }
    None
}

fn brackets_closed(value: &str) -> bool {
    let mut depth = 0i32;
    let mut quote = None;
    for c in value.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '[' => depth += 1,
            None if c == ']' => depth -= 1,
            None => {}
        }
    }
    depth <= 0
}

/// Une clé TOML, avec ses points : `a.b`, `a . "b"`. Renvoie les parties jointes par des points.
fn parse_key(text: &str) -> Option<String> {
    let mut parts = Vec::new();
    let mut cursor = Cursor { text, at: 0 };
    loop {
        cursor.skip_spaces();
        parts.push(cursor.key_part()?);
        cursor.skip_spaces();
        match cursor.next() {
            Some('.') => continue,
            None => break,
            Some(_) => return None,
        }
    }
    Some(parts.join("."))
}

/// Lecture caractère par caractère, pour TOML comme pour JSON.
struct Cursor<'a> {
    text: &'a str,
    at: usize,
}

/// Au-delà, un fichier est refusé plutôt que de risquer la pile.
const MAX_DEPTH: usize = 64;

impl Cursor<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.at..].chars().next()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += c.len_utf8();
        Some(c)
    }

    fn skip_spaces(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.next();
        }
    }

    /// Le numéro de ligne de la position courante, à partir de 1.
    fn line(&self) -> usize {
        self.text[..self.at].matches('\n').count() + 1
    }

    fn expect(&mut self, wanted: char) -> Result<(), String> {
        match self.next() {
            Some(c) if c == wanted => Ok(()),
            Some(c) => Err(format!("« {wanted} » attendu, « {c} » trouvé")),
            None => Err(format!("« {wanted} » attendu, fin du texte trouvée")),
        }
    }

    fn key_part(&mut self) -> Option<String> {
        match self.peek()? {
            '"' => self.string().ok(),
            '\'' => self.literal_string(),
            _ => {
                let start = self.at;
                while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                    self.next();
                }
                (self.at > start).then(|| self.text[start..self.at].to_owned())
            }
        }
    }

    /// Un texte entre guillemets doubles, avec les échappements de JSON (ceux de TOML en sont).
    fn string(&mut self) -> Result<String, String> {
        self.expect('"')?;
        let mut out = String::new();
        loop {
            match self.next() {
                None => return Err("texte sans guillemet fermant".into()),
                Some('"') => return Ok(out),
                Some('\\') => match self.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some('b') => out.push('\u{8}'),
                    Some('f') => out.push('\u{c}'),
                    Some('u') => {
                        let hex = self.text.get(self.at..self.at + 4).ok_or("échappement \\u incomplet")?;
                        let code = u32::from_str_radix(hex, 16).map_err(|_| "échappement \\u illisible")?;
                        self.at += 4;
                        out.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
                    }
                    Some(c @ ('"' | '\\' | '/')) => out.push(c),
                    _ => return Err("échappement inconnu".into()),
                },
                Some(c) => out.push(c),
            }
        }
    }

    /// Un texte TOML entre apostrophes, sans échappement.
    fn literal_string(&mut self) -> Option<String> {
        self.next();
        let start = self.at;
        let end = self.text[start..].find('\'')? + start;
        self.at = end + 1;
        Some(self.text[start..end].to_owned())
    }

    /// Une valeur TOML. Une table en ligne donne une valeur par clé, sous `key` ; le reste, une
    /// seule.
    fn toml_value(&mut self, key: String, out: &mut Vec<(String, Value)>, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("valeur trop imbriquée".into());
        }
        self.skip_spaces();
        match self.peek() {
            None => return Err("valeur manquante".into()),
            Some('{') => {
                self.next();
                self.skip_spaces();
                if self.peek() == Some('}') {
                    self.next();
                    return Ok(());
                }
                loop {
                    self.skip_spaces();
                    let start = self.at;
                    let rest = &self.text[start..];
                    let (inner, _) = split_assignment(rest).ok_or("« clé = valeur » attendu dans la table")?;
                    self.at = start + inner.len() + 1;
                    let inner = parse_key(inner).ok_or("clé illisible dans la table")?;
                    let full = if key.is_empty() { inner } else { format!("{key}.{inner}") };
                    self.toml_value(full, out, depth + 1)?;
                    self.skip_spaces();
                    match self.next() {
                        Some(',') => continue,
                        Some('}') => return Ok(()),
                        _ => return Err("« , » ou « } » attendu dans la table".into()),
                    }
                }
            }
            Some('[') => {
                self.skip_array()?;
                out.push((key, Value::Other("un tableau")));
            }
            Some('"') => {
                self.string()?;
                out.push((key, Value::Other("du texte")));
            }
            Some('\'') => {
                self.literal_string().ok_or("texte sans apostrophe fermante")?;
                out.push((key, Value::Other("du texte")));
            }
            Some(_) => {
                let start = self.at;
                while self.peek().is_some_and(|c| !c.is_whitespace() && c != ',' && c != '}' && c != ']') {
                    self.next();
                }
                let word = &self.text[start..self.at];
                out.push((key, toml_scalar(word).ok_or_else(|| format!("valeur illisible : {word}"))?));
            }
        }
        Ok(())
    }

    fn skip_array(&mut self) -> Result<(), String> {
        let mut depth = 0;
        loop {
            match self.peek() {
                None => return Err("tableau sans crochet fermant".into()),
                Some('"') => {
                    self.string()?;
                    continue;
                }
                Some('\'') => {
                    self.literal_string().ok_or("texte sans apostrophe fermante")?;
                    continue;
                }
                Some('[') => depth += 1,
                Some(']') => depth -= 1,
                Some(_) => {}
            }
            self.next();
            if depth == 0 {
                return Ok(());
            }
        }
    }
}

/// Un entier TOML (`1_024`, `+5`, `0x10`), ou le type de ce qui n'en est pas un.
fn toml_scalar(word: &str) -> Option<Value> {
    match word {
        "true" | "false" => return Some(Value::Other("un booléen")),
        "inf" | "+inf" | "-inf" | "nan" | "+nan" | "-nan" => return Some(Value::Other("un nombre à virgule")),
        _ => {}
    }
    let (negative, body) = match word.as_bytes().first()? {
        b'-' => (true, &word[1..]),
        b'+' => (false, &word[1..]),
        _ => (false, word),
    };
    let (radix, digits) = match body.get(..2) {
        Some("0x") => (16, &body[2..]),
        Some("0o") => (8, &body[2..]),
        Some("0b") => (2, &body[2..]),
        _ => (10, body),
    };
    let digits: String = digits.chars().filter(|&c| c != '_').collect();
    if let Ok(number) = i128::from_str_radix(&digits, radix) {
        return Some(Value::Integer(if negative { -number } else { number }));
    }
    let decimal = radix == 10 && !digits.is_empty();
    if decimal && digits.parse::<f64>().is_ok() {
        return Some(Value::Other("un nombre à virgule"));
    }
    if decimal && digits.chars().next().is_some_and(|c| c.is_ascii_digit()) && (digits.contains('-') || digits.contains(':')) {
        return Some(Value::Other("une date"));
    }
    None
}

// --- JSON -----------------------------------------------------------------------------------------

/// Lit un fichier JSON de data pack : un objet, dont les objets imbriqués donnent des clés à
/// points (`{"copper": {"tier_1": {"bandwidth": 20}}}` vaut `{"copper.tier_1.bandwidth": 20}`).
/// Un fichier mal formé est refusé en entier.
pub fn parse_json(text: &str) -> Result<Parsed, String> {
    let mut cursor = Cursor { text, at: 0 };
    let mut parsed = Parsed::default();
    cursor.skip_spaces();
    // Un BOM en tête de fichier, laissé par certains éditeurs.
    if cursor.peek() == Some('\u{feff}') {
        cursor.next();
        cursor.skip_spaces();
    }
    if cursor.peek() != Some('{') {
        return Err("ligne 1 : un objet JSON est attendu".into());
    }
    let mut entries = Vec::new();
    let read = cursor.json_value(String::new(), &mut entries, 0).and_then(|()| {
        cursor.skip_spaces();
        if cursor.at < text.len() { Err("texte en trop après l'objet".into()) } else { Ok(()) }
    });
    if let Err(message) = read {
        return Err(format!("ligne {} : {message}", cursor.line()));
    }
    let mut seen = HashSet::new();
    for entry in entries {
        if !seen.insert(entry.key.clone()) {
            parsed.warnings.push(format!(
                "ligne {} : {} est déjà donnée plus haut : la dernière valeur l'emporte",
                entry.line, entry.key
            ));
        }
        parsed.entries.push(entry);
    }
    Ok(parsed)
}

impl Cursor<'_> {
    fn json_value(&mut self, key: String, out: &mut Vec<Entry>, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("valeur trop imbriquée".into());
        }
        self.skip_spaces();
        let line = self.line();
        let push = |out: &mut Vec<Entry>, value: Value| out.push(Entry { key: key.clone(), value, line });
        match self.peek() {
            None => return Err("valeur manquante".into()),
            Some('{') => {
                self.next();
                self.skip_spaces();
                if self.peek() == Some('}') {
                    self.next();
                    return Ok(());
                }
                loop {
                    self.skip_spaces();
                    let inner = self.string()?;
                    self.skip_spaces();
                    self.expect(':')?;
                    let full = if key.is_empty() { inner } else { format!("{key}.{inner}") };
                    self.json_value(full, out, depth + 1)?;
                    self.skip_spaces();
                    match self.next() {
                        Some(',') => continue,
                        Some('}') => return Ok(()),
                        _ => return Err("« , » ou « } » attendu".into()),
                    }
                }
            }
            Some('[') => {
                self.next();
                self.skip_spaces();
                if self.peek() == Some(']') {
                    self.next();
                } else {
                    loop {
                        self.json_value(String::new(), &mut Vec::new(), depth + 1)?;
                        self.skip_spaces();
                        match self.next() {
                            Some(',') => continue,
                            Some(']') => break,
                            _ => return Err("« , » ou « ] » attendu".into()),
                        }
                    }
                }
                push(out, Value::Other("un tableau"));
            }
            Some('"') => {
                self.string()?;
                push(out, Value::Other("du texte"));
            }
            Some(_) => {
                let start = self.at;
                while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.')) {
                    self.next();
                }
                let word = &self.text[start..self.at];
                let value = match word {
                    "true" | "false" => Value::Other("un booléen"),
                    "null" => Value::Other("null"),
                    _ if word.bytes().all(|b| b.is_ascii_digit() || b == b'-') => {
                        Value::Integer(word.parse().map_err(|_| format!("nombre illisible : {word}"))?)
                    }
                    _ if word.parse::<f64>().is_ok() => Value::Other("un nombre à virgule"),
                    _ => return Err(format!("valeur illisible : {word}")),
                };
                push(out, value);
            }
        }
        Ok(())
    }
}
