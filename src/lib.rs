//! Nexus : stockage et automatisation inspirés du matériel informatique.
//!
//! Ce crate relie le jeu au moteur (`src/engine/`, sans dépendance au jeu). Règles :
//! `docs/spec.md` ; architecture : `docs/conception.md`.

mod blocks;
mod commands;
mod indicators;
mod items;
mod persist;
mod world;

use std::sync::Arc;

use mod_api::{
    Flow, HostSide, Hooks, LevelTickPostEvent, LevelUnloadEvent, RegisterCommandsEvent, Registrar,
    RegistrationContext, RunModCommandEvent, ServerHost,
};

use crate::world::World;

#[derive(Default)]
struct Nexus {
    world: Arc<World>,
}

#[mod_api::horizon_mod]
impl Hooks for Nexus {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        blocks::register(r, &self.world);
    }

    /// Le moteur avance une fois par tick serveur et par niveau, après les block entities.
    fn level_tick_post(&self, host: HostSide, _: &mut LevelTickPostEvent) {
        if let HostSide::Server(host) = host {
            self.world.tick(host);
        }
    }

    fn level_unload(&self, _: &mut dyn ServerHost, event: &mut LevelUnloadEvent<'_>) {
        self.world.unload(event.dimension);
    }

    fn register_commands(&self, _: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        commands::register(event);
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut RunModCommandEvent<'_>) -> Flow {
        commands::run(&self.world, host, event)
    }
}
