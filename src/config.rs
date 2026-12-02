//! L'équilibrage du serveur (conception, « Configuration ») : le fichier
//! `config/nexus/balance.toml`, relu dès qu'il change, puis les fichiers JSON des data packs
//! (`data/<espace de noms>/nexus/balance/*.json`), relus à `/reload`. Les data packs l'emportent
//! sur le fichier, et entre eux le dernier dans l'ordre des identifiants (espace de noms, puis
//! nom). Les niveaux chargés prennent le nouvel équilibrage à leur tick suivant.
//!
//! Le fichier est de type `Server` : un monde peut avoir le sien dans `serverconfig/`.
//!
//! Les avertissements (clé inconnue, valeur hors bornes, fichier illisible) vont dans le journal
//! du serveur. On ne peut y écrire qu'une fois le monde ouvert : ils attendent le tick suivant.

use std::sync::{Arc, Mutex, MutexGuard};

use mod_api::{
    Config, ConfigFile, ConfigKind, ConsoleLevel, FileToIdConverter, Identifier, ReloadApply,
    ReloadResourceError, ServerHost, ServerReloadContext, ServerReloadListener, ServerReloadListeners,
};
use nexus_engine::{Balance, Entry, parse_json, parse_toml};

const MOD_ID: &str = "nexus";
/// Relatif à `config/`.
const FILE: &str = "nexus/balance.toml";
/// Relatif à `data/<espace de noms>/`.
const PACK_DIRECTORY: &str = "nexus/balance";

#[derive(Default)]
struct State {
    /// Les valeurs du fichier de config.
    file: Vec<Entry>,
    /// Celles des data packs, fichier par fichier, dans l'ordre où elles s'appliquent.
    packs: Vec<(String, Vec<Entry>)>,
    balance: Balance,
    /// Change à chaque nouvel équilibrage.
    version: u64,
    /// Les lignes à écrire dans le journal du serveur au prochain tick.
    log: Vec<(ConsoleLevel, String)>,
}

impl State {
    fn report(&mut self, source: &str, warnings: &[String]) {
        let lines = warnings.iter().map(|warning| (ConsoleLevel::Warn, format!("{source}, {warning} : valeur ignorée")));
        self.log.extend(lines);
    }
}

#[derive(Default)]
pub struct BalanceConfig {
    state: Mutex<State>,
}

impl BalanceConfig {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// `register_configs` : le fichier, écrit avec chaque clé en commentaire s'il manque.
    pub fn declare(configs: &mut Vec<Config>) {
        configs.push(Config::new(MOD_ID, ConfigKind::Server, &Balance::default().to_toml()).file(FILE));
    }

    /// `config_loading` et `config_reloading` : le texte du fichier, s'il s'agit du nôtre.
    pub fn file_read(&self, config: &ConfigFile) {
        if !is_ours(config) {
            return;
        }
        let parsed = parse_toml(&config.text);
        let name = format!("config/{}", config.file);
        let warnings = Balance::default().apply(&parsed.entries);
        self.update(|state| {
            state.report(&name, &parsed.warnings);
            state.report(&name, &warnings);
            state.file = parsed.entries;
        });
    }

    /// `config_unloading` : le monde ferme ; le suivant relira son fichier.
    pub fn file_dropped(&self, config: &ConfigFile) {
        if is_ours(config) {
            self.update(|state| state.file.clear());
        }
    }

    /// `add_server_reload_listeners` : lit les data packs à chaque chargement des données.
    pub fn listen(self: &Arc<Self>, listeners: &mut dyn ServerReloadListeners) {
        let (Ok(id), Ok(converter)) = (Identifier::parse("nexus:balance"), FileToIdConverter::json(PACK_DIRECTORY)) else {
            return;
        };
        if let Err(error) = listeners.add_listener(id, converter, Arc::new(PackListener { config: self.clone() })) {
            self.state().log.push((ConsoleLevel::Error, format!("data packs d'équilibrage non lus : {error:?}")));
        }
    }

    /// L'équilibrage en vigueur et sa version.
    pub fn current(&self) -> (u64, Balance) {
        let state = self.state();
        (state.version, state.balance.clone())
    }

    /// Le nouvel équilibrage, s'il a changé depuis la version `seen`.
    pub fn newer_than(&self, seen: u64) -> Option<(u64, Balance)> {
        let state = self.state();
        (state.version != seen).then(|| (state.version, state.balance.clone()))
    }

    /// Écrit dans le journal du serveur ce qui attendait. Appelé à chaque tick.
    pub fn flush_log(&self, host: &dyn ServerHost) {
        let lines = std::mem::take(&mut self.state().log);
        for (level, line) in lines {
            let _ = host.messages().console_log(MOD_ID, level, &line);
        }
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state();
        change(&mut state);
        let mut balance = Balance::default();
        // Les avertissements ont été donnés à la lecture de chaque fichier.
        balance.apply(&state.file);
        for (_, entries) in &state.packs {
            balance.apply(entries);
        }
        if balance == state.balance {
            return;
        }
        let changes = state.balance.differences(&balance);
        let lines = changes.into_iter().map(|(key, before, after)| (ConsoleLevel::Info, format!("équilibrage : {key} = {after} (avant : {before})")));
        state.log.extend(lines);
        state.balance = balance;
        state.version += 1;
    }
}

fn is_ours(config: &ConfigFile) -> bool {
    config.mod_id == MOD_ID && config.file == FILE
}

/// Lit les fichiers des data packs pendant la préparation du rechargement ; les publie à
/// l'application, en même temps que le reste des données.
struct PackListener {
    config: Arc<BalanceConfig>,
}

impl ServerReloadListener for PackListener {
    fn prepare(&self, context: &ServerReloadContext) -> Result<Box<dyn ReloadApply>, ReloadResourceError> {
        let mut packs = Vec::new();
        let mut log = State::default();
        for id in context.list() {
            let name = format!("data/{}/{PACK_DIRECTORY}/{}.json", id.namespace(), id.path());
            let Some(text) = context.read(id).and_then(|bytes| std::str::from_utf8(bytes).ok()) else {
                log.log.push((ConsoleLevel::Warn, format!("{name} : illisible (pas du texte UTF-8), fichier ignoré")));
                continue;
            };
            match parse_json(text) {
                Ok(parsed) => {
                    log.report(&name, &parsed.warnings);
                    log.report(&name, &Balance::default().apply(&parsed.entries));
                    packs.push((name, parsed.entries));
                }
                Err(message) => log.log.push((ConsoleLevel::Warn, format!("{name}, {message} : fichier ignoré"))),
            }
        }
        self.config.state().log.append(&mut log.log);
        let config = self.config.clone();
        Ok(<dyn ReloadApply>::new(move || config.update(|state| state.packs = packs)))
    }
}
