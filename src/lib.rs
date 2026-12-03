//! Nexus : stockage et automatisation inspirés du matériel informatique.
//!
//! Ce crate relie le jeu au moteur (`src/engine/`, sans dépendance au jeu). Règles :
//! `docs/spec.md` ; architecture : `docs/conception.md`.

mod api;
mod blocks;
mod commands;
mod config;
mod crafting;
mod exchanger;
mod fabricator;
mod indicators;
mod items;
mod log;
mod net;
mod persist;
mod phone;
mod port;
mod programs;
mod rack;
mod scheduler;
mod sharing;
mod sessions;
mod terminal;
mod terminal_client;
mod terminal_screen;
mod tutorial;
mod world;

use std::sync::Arc;

/// `nexus-api` 1.0, publié par la racine du mod : un autre mod natif le déclare dans son
/// `horizon-mod.toml` (`[dependencies] nexus = "^0.1"`) et appelle `nexus::NETWORK`.
pub use nexus_api::{ApiError, NETWORK, NexusNetwork, OrderState, OrderView, VERSION};

use mod_api::{
    AddServerReloadListenersEvent, ClientHost, ConfigLoadingEvent, ConfigReloadingEvent,
    ConfigUnloadingEvent, Flow, Host, HostSide, Hooks, LevelTickPostEvent, LevelUnloadEvent,
    PlayerContainerCloseEvent, RegisterCommandsEvent, RegisterConfigsEvent, Registrar,
    RegistrationContext, RunModCommandEvent, ScreenCharTypedPreEvent, ScreenKeyPressedPreEvent,
    RightClickBlockEvent, ScreenMouseScrolledPreEvent, ScreenView, ServerHost, TriState, ScreenRenderBackgroundEvent,
    ScreenRenderPostEvent, ScreenMouseButtonPressedPreEvent, MenuClickedEvent, ClientTickPostEvent, ItemTooltipEvent,
    ScreenMouseDraggedPreEvent,
};

use crate::config::BalanceConfig;
use crate::port::PortClient;
use crate::terminal_client::TerminalClient;
use crate::world::World;

#[derive(Default)]
struct Nexus {
    /// L'état du serveur (moteur, sessions).
    world: Arc<World>,
    /// L'écran du terminal côté client. Une seule instance du mod sert le client et le serveur
    /// intégré : les deux états restent séparés.
    terminal: Arc<TerminalClient>,
    /// Les cases de filtre du port dont l'écran est ouvert, côté client.
    port: Arc<PortClient>,
    /// Les règles du planificateur dont l'écran est ouvert, côté client.
    scheduler: Arc<scheduler::SchedulerClient>,
    /// Les tutoriels 3D, côté client.
    tutorial: Arc<tutorial::TutorialClient>,
}

fn is_terminal(screen: &ScreenView<'_>) -> bool {
    screen.menu == Some(terminal::MENU) || screen.menu == Some(phone::MENU)
}

#[mod_api::horizon_mod]
impl Hooks for Nexus {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        // Les antennes satellite gardent chargés les chunks de leurs liaisons (spec 11.1).
        let tickets = r.register_ticket_controller("satellite", false);
        self.world.set_ticket_controller(tickets);
        blocks::register(r, &self.world, &self.terminal, &self.port, &self.scheduler);
        net::register(r, self.world.clone(), self.terminal.clone(), self.port.clone(), self.scheduler.clone());
    }

    /// Un clic droit sur un appareil qui a une action (lecteur, PC, baie, port) n'utilise pas
    /// l'objet en main, sauf accroupi, comme un coffre. L'action ne tourne que sur le serveur :
    /// sans ce réglage, aussi lu par le client, le client prédit la pose du bloc tenu en main et
    /// le retire de son inventaire alors que le serveur le garde.
    fn right_click_block(&self, mut host: HostSide, event: &mut RightClickBlockEvent<'_>) -> Flow {
        let host: &dyn Host = match &mut host {
            HostSide::Server(host) => &**host,
            HostSide::Client(host) => &**host,
        };
        let click = event.click;
        let acts = host
            .level(click.dimension.key().id())
            .and_then(|level| level.block(host, click.pos))
            .is_some_and(|block| blocks::acts_on_click(&block.id(host)));
        // Le client voit la posture accroupie de son joueur, pas toujours sa touche ; le serveur
        // voit la touche.
        let sneaking = u32::try_from(click.player_entity_id).ok().and_then(|id| host.entity(id)).is_some_and(|entity| {
            entity.is_shift_key_down(host).unwrap_or(false) || entity.is_crouching(host).unwrap_or(false)
        });
        if acts && !sneaking {
            *event.use_item = TriState::False;
        }
        Flow::Continue
    }

    /// `config/nexus/balance.toml` (spec : toute valeur numérique est une clé de config).
    fn register_configs(&self, _: HostSide, event: &mut RegisterConfigsEvent<'_>) {
        BalanceConfig::declare(event.configs);
    }

    fn config_loading(&self, _: HostSide, event: &mut ConfigLoadingEvent<'_>) {
        self.world.balance.file_read(event.config);
    }

    fn config_reloading(&self, _: HostSide, event: &mut ConfigReloadingEvent<'_>) {
        self.world.balance.file_read(event.config);
    }

    fn config_unloading(&self, _: &mut dyn ServerHost, event: &mut ConfigUnloadingEvent<'_>) {
        self.world.balance.file_dropped(event.config);
    }

    /// Les data packs peuvent changer l'équilibrage, par-dessus le fichier de config.
    fn add_server_reload_listeners(&self, _: &dyn Host, event: &mut AddServerReloadListenersEvent<'_>) {
        self.world.balance.listen(event.listeners);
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

    fn player_container_close(&self, _: &mut dyn ServerHost, event: &mut PlayerContainerCloseEvent<'_>) {
        self.world.close_terminal(event.player);
    }

    /// Le terminal du smartphone : son menu n'a pas de bloc, il se dessine ici.
    fn screen_render_background(&self, host: &dyn ClientHost, event: &mut ScreenRenderBackgroundEvent<'_>) {
        phone::draw(&self.terminal, host, event);
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        phone::draw_tooltip(&self.terminal, host, event);
        self.tutorial.draw(host, event.draw, event.screen);
    }

    fn screen_mouse_button_pressed_pre(&self, host: &dyn ClientHost, event: &mut ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
        if let Flow::Cancel = self.tutorial.mouse_pressed(host, event.screen, event.button) {
            return Flow::Cancel;
        }
        phone::click(&self.terminal, host, event)
    }

    /// Les tutoriels 3D : W maintenu sur un objet, et l'avancée de la scène ouverte.
    fn client_tick_post(&self, host: &mut dyn ClientHost, _: &mut ClientTickPostEvent) {
        self.tutorial.tick(host);
    }

    fn item_tooltip(&self, host: &dyn ClientHost, event: &mut ItemTooltipEvent<'_>) {
        self.tutorial.tooltip(host, event);
    }

    fn screen_mouse_dragged_pre(&self, host: &dyn ClientHost, event: &mut ScreenMouseDraggedPreEvent<'_>) -> Flow {
        self.tutorial.mouse_dragged(host, event.delta)
    }

    /// Un clic dans l'écran du smartphone qui n'a rien déplacé : la case de dépôt, ou maj + clic
    /// sur une pile de l'inventaire.
    fn menu_clicked(&self, _: &mut dyn ServerHost, event: &mut MenuClickedEvent) {
        self.world.phone_menu_click(event.uuid, event.slot, event.mode);
    }

    /// La molette fait défiler la grille du terminal.
    fn screen_mouse_scrolled_pre(&self, host: &dyn ClientHost, event: &mut ScreenMouseScrolledPreEvent<'_>) -> Flow {
        if let Flow::Cancel = self.tutorial.mouse_scrolled(host, event.scroll[1]) {
            return Flow::Cancel;
        }
        if !is_terminal(event.screen) || event.scroll[1] == 0.0 {
            return Flow::Continue;
        }
        self.terminal.scroll_by(if event.scroll[1] > 0.0 { -1 } else { 1 });
        Flow::Cancel
    }

    /// Quand la recherche a le focus, les caractères tapés y vont.
    fn screen_char_typed_pre(&self, _: &dyn ClientHost, event: &mut ScreenCharTypedPreEvent<'_>) -> Flow {
        if !is_terminal(event.screen) || !self.terminal.focused() {
            return Flow::Continue;
        }
        self.terminal.type_char(event.c);
        Flow::Cancel
    }

    /// Quand la recherche a le focus, aucune touche ne ferme l'écran ni ne déplace d'objet :
    /// Retour arrière efface, Échap et Entrée rendent la main.
    fn screen_key_pressed_pre(&self, host: &dyn ClientHost, event: &mut ScreenKeyPressedPreEvent<'_>) -> Flow {
        if let Flow::Cancel = self.tutorial.key_pressed(host, event.key) {
            return Flow::Cancel;
        }
        if !is_terminal(event.screen) || !self.terminal.focused() {
            return Flow::Continue;
        }
        if event.key.ends_with("backspace") {
            self.terminal.backspace();
        } else if event.key.ends_with("escape") || event.key.ends_with("enter") {
            self.terminal.focus(false);
        }
        Flow::Cancel
    }

}
