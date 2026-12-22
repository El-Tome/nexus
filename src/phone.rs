//! Le smartphone (spec 10) : le terminal du PC, sur soi.
//!
//! On le lie à un réseau d'un clic droit sur un PC de ce réseau, ce qui recharge aussi sa
//! batterie. Clic droit en l'air : le terminal s'ouvre, s'il reste de la batterie et qu'une
//! borne Wi-Fi alimentée du réseau couvre le joueur. Il travaille par la borne, à la cadence
//! d'un PC. Ouvert, il consomme 1 FE par tick ; il se ferme hors de portée ou batterie vide.
//!
//! Son menu n'a pas de bloc : le client dessine le terminal par les crochets d'écran génériques
//! et envoie ses actions au serveur par un paquet (`PhoneAction`), que le serveur traite au
//! tick suivant du niveau du joueur.

use mod_api::{
    payload_schema_leaf, ClientHost, Compound, Flow, Host, ItemStack, PayloadCodec, PayloadDecodeError, PayloadId,
    PayloadReader, PayloadWriter, ScreenMouseButtonPressedPreEvent, ScreenRenderBackgroundEvent, ScreenRenderPostEvent,
    ScreenView, Tag, Text, VarInt,
};

use crate::items;
use crate::terminal_client::TerminalClient;
use crate::terminal_screen;

pub const ITEM: &str = "nexus:smartphone";
/// Le menu déclaré dans `data/nexus/horizon/menu/smartphone.json` : aucun emplacement à lui.
pub const MENU: &str = "nexus:smartphone";
/// La batterie pleine, en FE (spec 13).
pub const BATTERY: u64 = 50_000;
/// Ce qu'il consomme ouvert, prélevé chaque seconde : 1 FE par tick.
pub const DRAIN_PER_SECOND: u64 = 20;

/// Le menu du chargeur, déclaré dans `data/nexus/horizon/menu/phone_charger.json`.
pub const CHARGER_MENU: &str = "nexus:phone_charger";
pub const CHARGER: &str = "nexus:phone_charger";
/// Ce qu'un chargeur met dans la batterie, au plus, par seconde.
pub const CHARGE_PER_SECOND: u64 = 10_000;

/// L'écran du chargeur : sa case, au milieu.
pub fn charger_screen() -> mod_api::Screen {
    mod_api::Screen {
        width: 176.0,
        height: 166.0,
        slots: vec![Some(crate::blocks::slot([80.0, 20.0]))],
        inventory_y: 84.0,
        inventory_x: 8.0,
        armor_x: 0.0,
        armor_y: 0.0,
        offhand_x: 0.0,
        offhand_y: 0.0,
        own_labels: false,
        own_background: false,
        recipe_book: None,
        recipe_book_toggle: None,
    }
}

/// Sous la case : la batterie du smartphone posé (données du menu : pourcentage, ou -1).
pub fn draw_charger(host: &dyn ClientHost, draw: &mut dyn mod_api::DrawContext, origin: [f32; 2], data: &[i32]) {
    let tr = |key: &str, fallback: &str| host.translate(key).unwrap_or_else(|| fallback.to_owned());
    let text = match data.first().copied().unwrap_or(-1) {
        -1 => tr("nexus.charger.empty", "Posez un smartphone lié"),
        percent => format!("{} : {percent} %", tr("nexus.phone.battery", "Batterie")),
    };
    let width = draw.text_width(&text);
    draw.text(&text, [origin[0] + (176.0 - width) / 2.0, origin[1] + 44.0], 0xFF40_4040, false);
}

/// Le canal des actions du smartphone vers le serveur.
pub const ACTION_CHANNEL: &str = "nexus:phone_action";

/// Le type de menu du smartphone.
pub fn menu_key(host: &dyn Host) -> Option<mod_api::MenuKey> {
    host.menu_keys().into_iter().find(|&key| key.id(host) == MENU)
}

/// Ce que porte un smartphone lié.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhoneData {
    /// L'identifiant du réseau (`NetworkId`).
    pub network: u64,
    pub dimension: String,
    /// Sa batterie, en FE.
    pub battery: u64,
}

pub fn is_phone(host: &dyn Host, stack: &ItemStack) -> bool {
    items::is_item(host, stack, ITEM)
}

/// Le réseau et la batterie d'un smartphone, s'il est lié.
pub fn data(stack: &ItemStack) -> Option<PhoneData> {
    let Tag::Compound(data) = items::data_of(stack, "nexus_phone")? else { return None };
    let long = |name: &str| match data.get(&name.into()) {
        Some(Tag::Long(value)) => Some(*value as u64),
        _ => None,
    };
    let dimension = match data.get(&"dimension".into()) {
        Some(Tag::String(dimension)) => dimension.to_string().ok()?,
        _ => return None,
    };
    Some(PhoneData { network: long("network")?, dimension, battery: long("battery")? })
}

/// La même pile, liée à ce réseau avec cette batterie.
pub fn with_data(stack: ItemStack, data: &PhoneData) -> Option<ItemStack> {
    let compound: Compound = [
        ("network".into(), Tag::Long(data.network as i64)),
        ("dimension".into(), Tag::String(data.dimension.as_str().into())),
        ("battery".into(), Tag::Long(data.battery as i64)),
    ]
    .into();
    items::with_data(stack, "nexus_phone", Tag::Compound(compound))
}

/// L'infobulle : le réseau et la batterie, ou comment le lier.
pub fn tooltip(host: &dyn ClientHost, stack: &ItemStack, lines: &mut Vec<(Text, u32)>) {
    let tr = |key: &str, fallback: &str| host.translate(key).unwrap_or_else(|| fallback.to_owned());
    match data(stack) {
        Some(data) => {
            lines.push((Text::literal(format!("{} n°{}", tr("nexus.phone.network", "Réseau"), data.network)), u32::MAX));
            let percent = data.battery * 100 / BATTERY;
            lines.push((Text::literal(format!("{} : {percent} %", tr("nexus.phone.battery", "Batterie"))), u32::MAX));
        }
        None => lines.push((Text::literal(tr("nexus.phone.unlinked", "Non lié : clic droit avec sur un PC")), u32::MAX)),
    }
}

/// Une action du terminal du smartphone : l'identifiant de bouton qu'aurait envoyé le PC.
#[derive(Debug, Default)]
pub struct PhoneAction {
    pub action: i32,
}

impl PayloadCodec for PhoneAction {
    fn encode(&self, out: &mut PayloadWriter) {
        VarInt(self.action).encode(out);
    }

    fn decode(input: &mut PayloadReader<'_>) -> Result<Self, PayloadDecodeError> {
        Ok(PhoneAction { action: VarInt::decode(input)?.0 })
    }

    fn schema(_: &mut Vec<std::any::TypeId>) -> u64 {
        payload_schema_leaf("nexus:phone_action/1")
    }
}

/// Taille max du paquet d'action (un entier).
const ACTION_LIMIT: usize = 16;

fn is_phone_screen(screen: &ScreenView<'_>) -> bool {
    screen.menu == Some(MENU)
}

fn origin(screen: &ScreenView<'_>) -> [f32; 2] {
    [screen.rect[0], screen.rect[1]]
}

/// Le terminal, sous les objets et les infobulles du jeu.
pub fn draw(client: &TerminalClient, host: &dyn ClientHost, event: &mut ScreenRenderBackgroundEvent<'_>) {
    if is_phone_screen(event.screen) {
        terminal_screen::draw(client, host, event.draw, origin(event.screen));
    }
}

/// Par-dessus tout : la case de dépôt cachée (le menu en demande une, mais sur le smartphone on
/// range une pile en cliquant dessus dans l'inventaire), puis l'infobulle du terminal.
pub fn draw_tooltip(client: &TerminalClient, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
    if !is_phone_screen(event.screen) {
        return;
    }
    let [x, y] = origin(event.screen);
    let [fx, fy, fw, fh] = crate::terminal::Layout::of(host).deposit_frame();
    event.draw.fill([x + fx, y + fy, fw, fh], 0xFFC6_C6C6);
    let at = [event.screen.mouse[0] - x, event.screen.mouse[1] - y];
    if host.screen_menu().and_then(|menu| menu.hovered_slot(host)).is_some() {
        return;
    }
    let mut lines = Vec::new();
    terminal_screen::tooltip(client, host, at, &mut lines);
    if !lines.is_empty() {
        let lines: Vec<Text> = lines.into_iter().map(Text::literal).collect();
        let _ = event.draw.gui_tooltip(&lines, event.screen.mouse);
    }
}

/// Un clic sur le terminal (pas sur un emplacement) : l'action part au serveur par le paquet.
pub fn click(client: &TerminalClient, host: &dyn ClientHost, event: &mut ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    if !is_phone_screen(event.screen) || event.button > 1 {
        return Flow::Continue;
    }
    // Un emplacement (l'inventaire, la case de dépôt) reste au jeu.
    if host.screen_menu().and_then(|menu| menu.hovered_slot(host)).is_some() {
        return Flow::Continue;
    }
    let [x, y] = origin(event.screen);
    let at = [event.screen.mouse[0] - x, event.screen.mouse[1] - y];
    if !terminal_screen::hits(client, host, at) {
        return Flow::Continue;
    }
    if let Some(action) = terminal_screen::click(client, host, at, event.button == 1) {
        match mod_api::encode_payload(&PhoneAction { action }, ACTION_LIMIT) {
            Ok(bytes) => {
                if let Err(error) = host.queue_payload_to_server(&PayloadId(ACTION_CHANNEL.into()), mod_api::PayloadBytes(bytes)) {
                    eprintln!("[nexus] action du smartphone non envoyée : {error:?}");
                }
            }
            Err(error) => eprintln!("[nexus] action du smartphone illisible : {error:?}"),
        }
    }
    Flow::Cancel
}
