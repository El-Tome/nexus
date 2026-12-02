//! Le journal du serveur. `eprintln!` n'arrive pas dans le journal du jeu, et on ne peut y écrire
//! (`Messages::console_log`) qu'une fois le monde ouvert : les lignes attendent dans une file, que
//! le tick du monde vide (`flush`). Côté client, il n'y a pas de journal où écrire.

use std::sync::Mutex;

use mod_api::{ConsoleLevel, ServerHost};

pub const MOD_ID: &str = "nexus";

static QUEUE: Mutex<Vec<(ConsoleLevel, String)>> = Mutex::new(Vec::new());

fn push(level: ConsoleLevel, line: String) {
    QUEUE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push((level, line));
}

pub fn info(line: impl Into<String>) {
    push(ConsoleLevel::Info, line.into());
}

pub fn warn(line: impl Into<String>) {
    push(ConsoleLevel::Warn, line.into());
}

pub fn error(line: impl Into<String>) {
    push(ConsoleLevel::Error, line.into());
}

/// Écrit ce qui attendait. Appelé à chaque tick du monde.
pub fn flush(host: &dyn ServerHost) {
    let lines = std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
    for (level, line) in lines {
        let _ = host.messages().console_log(MOD_ID, level, &line);
    }
}
