//! L'écran de l'échangeur (spec 3.3) : ses quatre modules, et la chaleur de la baie qu'il
//! refroidit.
//!
//! Les modules sont de vrais emplacements du conteneur du bloc : le jeu les garde et les fait
//! tomber quand le bloc est cassé. Le moteur n'en tient qu'une copie, relue à chaque tick.

use mod_api::{ClientHost, DrawContext, Screen};
use nexus_engine::{DeviceId, Engine, EXCHANGER_MODULES, PAUSE_AT, RESUME_BELOW, SLOW_FROM};

/// Le menu déclaré dans `data/nexus/horizon/menu/exchanger.json`.
pub const MENU: &str = "nexus:exchanger";
pub const BLOCK: &str = "nexus:exchanger";

/// Les données du menu, dans l'ordre.
const HAS_RACK: usize = 0;
const TEMPERATURE: usize = 1;
const PRODUCED: usize = 2;
const DISSIPATED: usize = 3;
const PAUSED: usize = 4;
const SPEED: usize = 5;
const POWERED: usize = 6;
const OWN: usize = 7;
const NO_PUMP: usize = 8;
pub const DATA: usize = 9;

fn int(value: u64) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// Les données de l'écran d'un échangeur.
pub fn data(engine: &Engine, id: DeviceId) -> Vec<i32> {
    let mut data = vec![0; DATA];
    let Some(device) = engine.device(id) else { return data };
    data[POWERED] = i32::from(device.powered());
    data[OWN] = int(nexus_engine::cooling(engine.balance(), device.coolers()));
    let coolers = device.coolers();
    data[NO_PUMP] = i32::from(
        coolers.contains(&Some(nexus_engine::Cooler::Watercooling)) && !coolers.contains(&Some(nexus_engine::Cooler::Pump)),
    );
    data[SPEED] = 100;
    if let Some(heat) = engine.exchanger_rack(id).and_then(|rack| engine.rack_heat(rack)) {
        data[HAS_RACK] = 1;
        data[TEMPERATURE] = int(heat.temperature);
        data[PRODUCED] = int(heat.produced);
        data[DISSIPATED] = int(heat.dissipated);
        data[PAUSED] = i32::from(heat.paused);
        data[SPEED] = int(heat.speed);
    }
    data
}

const CELL: f32 = 18.0;
const SLOTS_X: f32 = 52.0;
const SLOTS_Y: f32 = 18.0;

pub fn screen() -> Screen {
    let slots = (0..EXCHANGER_MODULES).map(|index| Some(crate::blocks::slot([SLOTS_X + index as f32 * CELL, SLOTS_Y]))).collect();
    Screen {
        width: 176.0,
        height: 176.0,
        slots,
        // Dix pixels de plus que l'écran d'un coffre : quatre lignes d'état sous les modules.
        inventory_y: 94.0,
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

fn tr(host: &dyn ClientHost, key: &str, fallback: &str) -> String {
    host.translate(key).unwrap_or_else(|| fallback.to_owned())
}

/// Des dixièmes, avec le séparateur décimal de la langue : « 45,3 ».
fn tenths(host: &dyn ClientHost, value: i32) -> String {
    let separator = tr(host, "nexus.decimal", ",");
    format!("{}{separator}{}", value / 10, (value % 10).abs())
}

const GREY: u32 = 0xFF40_4040;
const GREEN: u32 = 0xFF00_7F00;
const ORANGE: u32 = 0xFFB0_6000;
const RED: u32 = 0xFFAA_0000;

/// Sous les modules : la température de la baie, ce qu'elle produit et dissipe, et l'effet.
pub fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], data: &[i32]) {
    let get = |index: usize| data.get(index).copied().unwrap_or(0);
    let line = |draw: &mut dyn DrawContext, row: f32, text: &str, color: u32| {
        draw.text(text, [origin[0] + 8.0, origin[1] + 40.0 + row * 10.0], color, false);
    };
    let own = format!("{} : −{} °C", tr(host, "nexus.exchanger.modules", "Modules"), tenths(host, get(OWN)));
    line(draw, 0.0, &own, GREY);
    if get(NO_PUMP) != 0 {
        line(draw, 3.0, &tr(host, "nexus.exchanger.no_pump", "Le watercooling attend une pompe"), ORANGE);
    }
    if get(HAS_RACK) == 0 {
        line(draw, 1.0, &tr(host, "nexus.exchanger.no_rack", "Collez-le à une baie"), RED);
        return;
    }
    if get(POWERED) == 0 {
        line(draw, 3.0, &tr(host, "nexus.exchanger.unpowered", "Sans énergie : modules à l'arrêt"), RED);
    }
    let temperature = get(TEMPERATURE);
    let color = if get(PAUSED) != 0 || temperature >= PAUSE_AT as i32 {
        RED
    } else if temperature > SLOW_FROM as i32 {
        ORANGE
    } else {
        GREEN
    };
    let rack = format!("{} : {} °C", tr(host, "nexus.exchanger.rack", "Baie"), tenths(host, temperature));
    line(draw, 1.0, &rack, color);
    let balance = format!("+{} / −{} °C", tenths(host, get(PRODUCED)), tenths(host, get(DISSIPATED)));
    draw.text(&balance, [origin[0] + 168.0 - draw.text_width(&balance), origin[1] + 50.0], GREY, false);
    let effect = if get(PAUSED) != 0 {
        format!("{} {} °C", tr(host, "nexus.exchanger.paused", "En pause jusqu'à"), RESUME_BELOW / 10)
    } else if get(SPEED) < 100 {
        format!("{} : {} %", tr(host, "nexus.exchanger.slowed", "Ralentie"), get(SPEED))
    } else {
        tr(host, "nexus.exchanger.normal", "Normale")
    };
    line(draw, 2.0, &effect, color);
}
