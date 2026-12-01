//! Les blocs de Nexus : câbles cuivre et lecteur de bureau.

use std::sync::Arc;

use mod_api::{
    BlockEntityPart, BlockEntityTickEvent, BlockEntityTickReply, BlockEntityTicksEvent, BlockPart,
    Host, InteractionResult, LevelSide, ModEnergyBuffer, OnBlockStateChangeEvent,
    Registrar, ServerHost, Tag, UseItemOnEvent, UseWithoutItemEvent,
};
use nexus_engine::Pos;

use crate::world::{Element, World};

pub const DRIVE: &str = "nexus:desktop_drive";
pub const CABLES: [&str; 3] = ["nexus:copper_cable_1", "nexus:copper_cable_2", "nexus:copper_cable_3"];

pub fn register(r: &mut dyn Registrar, world: &Arc<World>) {
    let drive_type = r.block_entity_type("desktop_drive").blocks(&["desktop_drive"]).build();
    r.block_entity_part(&drive_type, DrivePart { world: world.clone() })
        .expect("type de block entity du lecteur");
    let drive = r.block_key(DRIVE);
    // Le tampon du jeu reçoit l'énergie des autres mods ; chaque tick, le lecteur la verse dans
    // la réserve de son réseau.
    r.block_energy(
        &drive,
        ModEnergyBuffer {
            capacity: 1_000,
            max_insert: 1_000,
            max_extract: 0,
            insert_faces: [true; 6],
            extract_faces: [false; 6],
        },
    );
    for cable in CABLES {
        let key = r.block_key(cable);
        r.block_part(key, CablePart { world: world.clone() });
    }
}

/// Note la pose et le retrait d'un bloc de Nexus ; le moteur s'en charge au tick du niveau.
fn notice(world: &World, level: LevelSide<'_>, event: &OnBlockStateChangeEvent) {
    let LevelSide::Server(level) = level else { return };
    let old = level.state_block(event.old).and_then(Element::of_block);
    let new = level.state_block(event.new).and_then(Element::of_block);
    let pos = Pos::new(event.pos.x, event.pos.y, event.pos.z);
    world.block_changed(event.dimension.key().id(), pos, old, new);
}

pub struct CablePart {
    world: Arc<World>,
}

#[mod_api::horizon_part]
impl BlockPart for CablePart {
    fn on_block_state_change(&self, level: LevelSide, event: &mut OnBlockStateChangeEvent) {
        notice(&self.world, level, event);
    }
}

pub struct DrivePart {
    world: Arc<World>,
}

#[mod_api::horizon_part]
impl BlockPart for DrivePart {
    fn on_block_state_change(&self, level: LevelSide, event: &mut OnBlockStateChangeEvent) {
        notice(&self.world, level, event);
    }

    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        self.world.insert_floppy(host, event.click)
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        self.world.eject_floppy(host, event.click)
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for DrivePart {
    fn block_entity_ticks(&self, _: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let stored = match event.entity.nbt.get(&"energy".into()) {
            Some(Tag::Int(energy)) => u64::try_from(*energy).unwrap_or(0),
            _ => 0,
        };
        let [x, y, z] = event.pos;
        let accepted = if stored == 0 { 0 } else { self.world.feed_energy(host.dimension(), Pos::new(x, y, z), stored) };
        if accepted == 0 {
            *event.reply = BlockEntityTickReply::Unchanged;
            return;
        }
        let left = i32::try_from(stored - accepted).unwrap_or(i32::MAX);
        event.entity.nbt.insert("energy".into(), Tag::Int(left));
    }
}
