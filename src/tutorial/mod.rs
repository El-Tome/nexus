//! Les tutoriels 3D, côté client : dans un inventaire, maintenir W sur un objet de Nexus ouvre
//! son tutoriel, un écran du mod au-dessus du monde. Une petite construction s'y monte étape
//! par étape, avec des bulles de texte, des contours et des objets qui circulent ; on la tourne
//! à la souris, on avance ou on recule d'une étape, on passe d'une scène à l'autre.

mod content;
pub mod script;

use std::sync::Mutex;

use mod_api::{
    BlockMetadata, ClientHost, DrawContext, Flow, HostBlockStates, Identifier, ItemStack, ItemTooltipEvent, Scene as HorizonScene,
    SceneBlock, SceneSection, SceneView, ScreenView, StateConstraint, Text,
};

use self::content::all;
use self::script::{
    APPEAR_HEIGHT, APPEAR_TICKS, Block, Camera, Mark, SIDE_NAMES, Scene, Tr, along, links, path_length, wrap,
};

/// La vue de départ : depuis le sud-ouest, l'est à droite, un peu d'en haut.
const YAW: f32 = 145.0;
const PITCH: f32 = 30.0;

/// L'identifiant du mod, pour son écran à lui.
const MOD_ID: &str = "nexus";
/// Combien de ticks maintenir W sur un objet.
const HOLD_TICKS: u32 = 14;
/// La touche, comme le jeu la nomme.
const KEY: &str = "key.keyboard.w";

/// L'état des tutoriels côté client.
#[derive(Default)]
pub struct TutorialClient {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Le tutoriel ouvert.
    open: Option<Open>,
    /// L'objet sur lequel W est maintenu, et depuis combien de ticks.
    hold: Option<(usize, u32)>,
    /// Le tutoriel à ouvrir au prochain tick, une fois l'écran d'avant fermé.
    pending: Option<usize>,
    /// Revenir à l'inventaire du joueur à la fermeture.
    back_to_inventory: bool,
    /// Un bouton « Fermer » attend le prochain tick.
    close: bool,
}

struct Open {
    tutorial: usize,
    scene: usize,
    tick: u32,
    paused: bool,
    yaw: f32,
    pitch: f32,
    zoom: f32,
}

impl Open {
    fn new(tutorial: usize) -> Self {
        Open { tutorial, scene: 0, tick: 0, paused: false, yaw: YAW, pitch: PITCH, zoom: 1.0 }
    }

    fn scene(&self) -> &'static Scene {
        &all()[self.tutorial].scenes[self.scene]
    }

    fn go_to_scene(&mut self, scene: usize) {
        self.scene = scene;
        self.tick = 0;
        self.paused = false;
        self.zoom = 1.0;
    }
}

/// Les boutons du bas de l'écran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
    PreviousScene,
    PreviousStep,
    Pause,
    NextStep,
    NextScene,
    Close,
}

const BUTTONS: [Button; 6] =
    [Button::PreviousScene, Button::PreviousStep, Button::Pause, Button::NextStep, Button::NextScene, Button::Close];

fn tr(host: &dyn ClientHost, text: Tr) -> String {
    host.translate(text.key).unwrap_or_else(|| text.fr.to_owned())
}

/// Le cadre de la scène, dans un écran de `size` pixels.
fn scene_rect([w, h]: [f32; 2]) -> [f32; 4] {
    [16.0, 34.0, w - 16.0, h - 58.0]
}

/// Les boutons et leurs cadres (x, y, largeur, hauteur), centrés en bas de l'écran ; « Fermer »
/// à droite.
fn buttons([w, h]: [f32; 2]) -> Vec<(Button, [f32; 4])> {
    let (width, height, gap) = (26.0, 16.0, 4.0);
    let y = h - 36.0;
    let row = 5.0 * width + 4.0 * gap;
    let mut out: Vec<(Button, [f32; 4])> = BUTTONS[..5]
        .iter()
        .enumerate()
        .map(|(index, &button)| (button, [(w - row) / 2.0 + index as f32 * (width + gap), y, width, height]))
        .collect();
    out.push((Button::Close, [w - 16.0 - 48.0, y, 48.0, height]));
    out
}

fn inside(at: [f32; 2], [x, y, w, h]: [f32; 4]) -> bool {
    at[0] >= x && at[0] < x + w && at[1] >= y && at[1] < y + h
}

impl TutorialClient {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn mine(host: &dyn ClientHost) -> bool {
        host.mod_screen() == Some(MOD_ID)
    }

    /// Chaque tick du client : ouvrir ou fermer l'écran, avancer la scène, et compter W
    /// maintenu sur un objet survolé.
    pub fn tick(&self, host: &mut dyn ClientHost) {
        let mut state = self.state();
        if let Some(tutorial) = state.pending.take() {
            if host.current_screen().is_some() && !Self::mine(host) {
                host.close_screen();
            }
            if host.mod_screen_open(MOD_ID) {
                state.open = Some(Open::new(tutorial));
            }
            return;
        }
        if state.close {
            state.close = false;
            host.mod_screen_close(MOD_ID);
        }
        if state.open.is_some() && !Self::mine(host) {
            state.open = None;
            if std::mem::take(&mut state.back_to_inventory) && host.current_screen().is_none() {
                host.open_inventory();
            }
        }
        if let Some(open) = &mut state.open {
            let total = open.scene().total();
            if !open.paused && open.tick < total {
                open.tick += 1;
            }
            state.hold = None;
            return;
        }
        let hovered = host.screen_hovered_item().and_then(|key| content::for_key(&*host, key));
        match hovered.filter(|_| host.is_key_down(KEY)) {
            Some(tutorial) => {
                let held = match state.hold {
                    Some((same, ticks)) if same == tutorial => ticks + 1,
                    _ => 1,
                };
                if held >= HOLD_TICKS {
                    state.hold = None;
                    // Depuis l'inventaire du joueur (pas un coffre ni un PC), on y revient.
                    state.back_to_inventory =
                        host.current_screen().is_some_and(|screen| screen.id == "inventory" && screen.menu.is_none());
                    host.close_screen();
                    if host.mod_screen_open(MOD_ID) {
                        state.open = Some(Open::new(tutorial));
                    } else {
                        state.pending = Some(tutorial);
                    }
                } else {
                    state.hold = Some((tutorial, held));
                }
            }
            None => state.hold = None,
        }
    }

    /// La ligne de l'infobulle des objets qui ont un tutoriel.
    pub fn tooltip(&self, host: &dyn ClientHost, event: &mut ItemTooltipEvent<'_>) {
        if content::for_key(host, event.stack.item()).is_none() {
            return;
        }
        let text = host.translate("nexus.tuto.hold").unwrap_or_else(|| "Maintenir [W] : tutoriel 3D".to_owned());
        event.lines.push((Text::literal(text), 0xFF70_7888));
    }

    /// Dessine l'écran du tutoriel, ou la jauge de W maintenu sur un autre écran.
    pub fn draw(&self, host: &dyn ClientHost, draw: &mut dyn DrawContext, screen: &ScreenView<'_>) {
        let state = self.state();
        if !Self::mine(host) {
            if let Some((_, held)) = state.hold {
                let [x, y] = [screen.mouse[0] + 10.0, screen.mouse[1] - 20.0];
                draw.fill([x - 1.0, y - 1.0, 42.0, 5.0], 0xFF00_0000);
                draw.fill([x, y, 40.0 * held as f32 / HOLD_TICKS as f32, 3.0], 0xFF6B_7FD7);
            }
            return;
        }
        let Some(open) = &state.open else { return };
        draw_open(host, draw, open, screen);
    }

    pub fn mouse_pressed(&self, host: &dyn ClientHost, screen: &ScreenView<'_>, button: i32) -> Flow {
        if !Self::mine(host) {
            return Flow::Continue;
        }
        let mut state = self.state();
        let size = [screen.rect[2], screen.rect[3]];
        let hit = buttons(size).into_iter().find(|&(_, rect)| inside(screen.mouse, rect)).map(|(button, _)| button);
        if button != 0 {
            return Flow::Cancel;
        }
        if hit == Some(Button::Close) {
            state.close = true;
            return Flow::Cancel;
        }
        let Some(open) = &mut state.open else { return Flow::Cancel };
        let scenes = all()[open.tutorial].scenes.len();
        let scene = open.scene();
        let (step, step_tick) = scene.step_at(open.tick);
        match hit {
            Some(Button::PreviousScene) if open.scene > 0 => open.go_to_scene(open.scene - 1),
            Some(Button::NextScene) if open.scene + 1 < scenes => open.go_to_scene(open.scene + 1),
            // Au début d'une étape, on recule d'une ; sinon on la reprend.
            Some(Button::PreviousStep) => {
                let target = if step_tick < 10 { step.saturating_sub(1) } else { step };
                open.tick = scene.step_start(target);
            }
            Some(Button::NextStep) => open.tick = scene.step_start(step + 1).min(scene.total()),
            Some(Button::Pause) => {
                if open.tick >= scene.total() {
                    open.tick = 0;
                    open.paused = false;
                } else {
                    open.paused = !open.paused;
                }
            }
            _ => {}
        }
        Flow::Cancel
    }

    /// Glisser tourne la scène.
    pub fn mouse_dragged(&self, host: &dyn ClientHost, delta: [f32; 2]) -> Flow {
        if !Self::mine(host) {
            return Flow::Continue;
        }
        if let Some(open) = &mut self.state().open {
            open.yaw += delta[0] * 0.8;
            open.pitch = (open.pitch + delta[1] * 0.8).clamp(-10.0, 90.0);
        }
        Flow::Cancel
    }

    /// La molette zoome.
    pub fn mouse_scrolled(&self, host: &dyn ClientHost, scroll: f64) -> Flow {
        if !Self::mine(host) {
            return Flow::Continue;
        }
        if let Some(open) = &mut self.state().open {
            open.zoom = (open.zoom * if scroll > 0.0 { 1.12 } else { 1.0 / 1.12 }).clamp(0.4, 3.0);
        }
        Flow::Cancel
    }

    /// Flèches : étape précédente ou suivante ; espace : pause. Échap ferme, comme partout.
    pub fn key_pressed(&self, host: &dyn ClientHost, key: &str) -> Flow {
        if !Self::mine(host) || key.ends_with("escape") {
            return Flow::Continue;
        }
        let mut state = self.state();
        let Some(open) = &mut state.open else { return Flow::Continue };
        let scene = open.scene();
        let (step, _) = scene.step_at(open.tick);
        if key.ends_with(".left") {
            open.tick = scene.step_start(step.saturating_sub(1));
        } else if key.ends_with(".right") {
            open.tick = scene.step_start(step + 1).min(scene.total());
        } else if key.ends_with(".space") {
            open.paused = !open.paused;
        }
        Flow::Cancel
    }
}

/// L'état d'un bloc de la scène, ses câbles reliés à leurs voisins.
fn state_of(host: &dyn ClientHost, block: &Block, placed: &[&Block]) -> Option<mod_api::BlockState> {
    let key = host.block_key(block.id)?;
    let mut constraints: Vec<StateConstraint> =
        block.props.iter().map(|&(name, value)| StateConstraint::new(name, value)).collect();
    if let Some(links) = links(block.id, block.pos, placed) {
        for (side, linked) in SIDE_NAMES.iter().zip(links) {
            constraints.push(StateConstraint::new(*side, if linked { "true" } else { "false" }));
        }
    }
    host.block_states().of(key, &constraints).ok().map(Into::into)
}

fn item_stack(host: &dyn ClientHost, id: &str) -> Option<ItemStack> {
    Identifier::parse(id).ok().and_then(|id| host.item_key(&id)).and_then(|key| ItemStack::new(key, 1))
}

/// Un bouton sombre, plus clair au survol.
fn button(draw: &mut dyn DrawContext, rect: [f32; 4], label: &str, hovered: bool, enabled: bool) {
    let [x, y, w, h] = rect;
    draw.fill([x, y, w, h], if hovered && enabled { 0xFF6B_7FD7 } else { 0xFF4A_5060 });
    draw.fill([x + 1.0, y + 1.0, w - 2.0, h - 2.0], if hovered && enabled { 0xFF3A_4060 } else { 0xFF22_262E });
    let color = if enabled { 0xFFFF_FFFF } else { 0xFF70_7480 };
    let width = draw.text_width(label);
    draw.text(label, [x + (w - width) / 2.0, y + (h - 8.0) / 2.0], color, false);
}

fn draw_open(host: &dyn ClientHost, draw: &mut dyn DrawContext, open: &Open, screen: &ScreenView<'_>) {
    let size = draw.size();
    let [w, h] = size;
    let tutorial = &all()[open.tutorial];
    let scene = open.scene();
    let at_end = open.tick >= scene.total();
    let partial = if open.paused || at_end { 0.0 } else { screen.partial_tick };
    let (step_index, step_tick) = scene.step_at(open.tick);
    let step = &scene.steps[step_index];
    let time = step_tick as f32 + partial;

    draw.fill([0.0, 0.0, w, h], 0xF510_1216);

    // Les blocs posés ; ceux qui apparaissent à cette étape tombent en place, rangés à la fin
    // pour former une seule section.
    let placed = scene.blocks_at(step_index);
    let refs: Vec<&Block> = placed.iter().map(|(block, _)| block).collect();
    let falling = |at: Option<usize>| at == Some(step_index) && time < APPEAR_TICKS as f32;
    let mut blocks = Vec::new();
    let mut dropping = 0;
    for pass in [false, true] {
        for (block, at) in &placed {
            if falling(*at) != pass {
                continue;
            }
            if let Some(state) = state_of(host, block, &refs) {
                blocks.push(SceneBlock::new(block.pos, state, None));
                dropping += usize::from(pass);
            }
        }
    }
    let rect = scene_rect(size);
    let camera = Camera { center: scene.middle(), yaw: open.yaw, pitch: open.pitch, scale: fit(scene, rect) * open.zoom };
    let view = SceneView::new(camera.center, camera.yaw, camera.pitch, camera.scale);
    let mut sections = Vec::new();
    if dropping > 0 {
        let t = (time / APPEAR_TICKS as f32).clamp(0.0, 1.0);
        let lift = APPEAR_HEIGHT * (1.0 - t) * (1.0 - t);
        sections.push(SceneSection::new((blocks.len() - dropping) as u32, dropping as u32, [0.0, lift, 0.0], [0.0; 3], [0.0; 3]));
    }
    let _ = draw.draw_scene_with_sections(rect, &HorizonScene::new(blocks), view, &sections);

    // Les marques : contours et objets qui circulent.
    for mark in &step.marks {
        match mark {
            Mark::Outline { min, max, argb } => outline(draw, &camera, rect, *min, *max, *argb),
            Mark::Items { item, path } => {
                let Some(stack) = item_stack(host, item) else { continue };
                let length = path_length(path);
                let count = ((length / 1.2) as usize).max(1);
                for index in 0..count {
                    let distance = time * 0.06 + index as f32 * length / count as f32;
                    if let Some(point) = along(path, distance) {
                        let [x, y] = camera.project(rect, point);
                        draw.item_stack(&stack, [x - 6.0, y - 6.0], 12.0);
                    }
                }
            }
        }
    }

    // La bulle de l'étape, accrochée à son point.
    if let Some((text, anchor)) = step.text
        && time >= 4.0
    {
        let text = tr(host, text);
        let lines = wrap(&text, 150.0, |line| draw.text_width(line));
        let width = lines.iter().map(|line| draw.text_width(line)).fold(0.0, f32::max) + 8.0;
        let height = lines.len() as f32 * 10.0 + 6.0;
        // La bulle se range en haut de la scène, à droite de son point (à gauche s'il est trop
        // à droite) : elle cache rarement un bloc.
        let [ax, ay] = camera.project(rect, anchor);
        let bx = if ax + 12.0 + width <= w - 8.0 { ax + 12.0 } else { (ax - 12.0 - width).max(8.0) };
        let by = rect[1] + 2.0;
        let corner = if bx > ax { bx } else { bx + width };
        bubble_link(draw, [ax, ay], [corner, by + height]);
        draw.fill([bx - 1.0, by - 1.0, width + 2.0, height + 2.0], 0xFF6B_7FD7);
        draw.fill([bx, by, width, height], 0xF018_1C24);
        for (index, line) in lines.iter().enumerate() {
            draw.text(line, [bx + 4.0, by + 4.0 + index as f32 * 10.0], 0xFFFF_FFFF, false);
        }
    }

    // En-tête : l'icône, le titre du tutoriel et de la scène, le numéro de la scène.
    if let Some(icon) = item_stack(host, tutorial.icon) {
        draw.item_stack(&icon, [12.0, 9.0], 16.0);
    }
    draw.text(&tr(host, tutorial.title), [34.0, 9.0], 0xFFFF_FFFF, true);
    draw.text(&tr(host, scene.title), [34.0, 20.0], 0xFFA8_B0C0, false);
    let count = format!("{} {}/{}", tr(host, script::tr("nexus.tuto.scene", "Scène")), open.scene + 1, tutorial.scenes.len());
    let count_width = draw.text_width(&count);
    draw.text(&count, [w - 16.0 - count_width, 9.0], 0xFFA8_B0C0, false);

    // La frise : l'avancée, et un repère par étape.
    let (bar_x, bar_y, bar_w) = (16.0, h - 48.0, w - 32.0);
    draw.fill([bar_x, bar_y, bar_w, 3.0], 0xFF30_343C);
    let total = scene.total().max(1) as f32;
    let progress = ((open.tick as f32 + partial) / total).clamp(0.0, 1.0);
    draw.fill([bar_x, bar_y, bar_w * progress, 3.0], 0xFF6B_7FD7);
    for index in 1..scene.steps.len() {
        let x = bar_x + bar_w * scene.step_start(index) as f32 / total;
        draw.fill([x - 0.5, bar_y - 2.0, 1.0, 7.0], 0xFFD0_D4E0);
    }

    // Les boutons.
    let scenes = tutorial.scenes.len();
    for (which, rect) in buttons(size) {
        let (label, enabled) = match which {
            Button::PreviousScene => ("<<", open.scene > 0),
            Button::PreviousStep => ("<", true),
            Button::Pause if at_end => ("R", true),
            Button::Pause => (if open.paused { ">" } else { "||" }, true),
            Button::NextStep => (">", !at_end),
            Button::NextScene => (">>", open.scene + 1 < scenes),
            Button::Close => ("", true),
        };
        let label = if which == Button::Close { tr(host, script::tr("nexus.tuto.close", "Fermer")) } else { label.to_owned() };
        let hovered = inside(screen.mouse, rect);
        // À la fin d'une scène, la suivante attire l'œil.
        let glow = which == Button::NextScene && at_end && enabled;
        button(draw, rect, &label, hovered || glow, enabled);
    }
    let hint = tr(
        host,
        script::tr(
            "nexus.tuto.hint",
            "Glisser : tourner · Molette : zoom · ← → : étapes · Espace : pause · Échap : fermer",
        ),
    );
    let hint_width = draw.text_width(&hint);
    draw.text(&hint, [(w - hint_width) / 2.0, h - 14.0], 0xFF70_7888, false);
}

/// Les pixels par bloc pour que la scène (son sol et sa hauteur) tienne dans `rect`, vue de
/// départ : le zoom ne change pas quand on la tourne.
fn fit(scene: &Scene, rect: [f32; 4]) -> f32 {
    let unit = Camera { center: scene.middle(), yaw: YAW, pitch: PITCH, scale: 1.0 };
    let (mut low, mut high) = ([f32::MAX; 2], [f32::MIN; 2]);
    for i in 0..8 {
        let corner = [
            if i & 1 == 0 { 0.0 } else { scene.floor[0] as f32 },
            if i & 2 == 0 { 0.0 } else { scene.height() },
            if i & 4 == 0 { 0.0 } else { scene.floor[1] as f32 },
        ];
        let [x, y] = unit.project([0.0, 0.0, 0.0, 0.0], corner);
        low = [low[0].min(x), low[1].min(y)];
        high = [high[0].max(x), high[1].max(y)];
    }
    let width = (high[0] - low[0]).max(1.0);
    let height = (high[1] - low[1]).max(1.0);
    (0.9 * (rect[2] - rect[0]) / width).min(0.9 * (rect[3] - rect[1]) / height)
}

/// Un trait d'un pixel et demi entre deux points de l'écran.
fn segment(draw: &mut dyn DrawContext, a: [f32; 2], b: [f32; 2], width: f32, argb: u32) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = (dx * dx + dy * dy).sqrt();
    if length < 0.01 {
        return;
    }
    let (nx, ny) = (-dy / length * width / 2.0, dx / length * width / 2.0);
    draw.quad([[a[0] + nx, a[1] + ny], [b[0] + nx, b[1] + ny], [b[0] - nx, b[1] - ny], [a[0] - nx, a[1] - ny]], argb);
}

/// Le contour d'une boîte, ses douze arêtes projetées.
fn outline(draw: &mut dyn DrawContext, camera: &Camera, rect: [f32; 4], min: [f32; 3], max: [f32; 3], argb: u32) {
    let corner = |i: usize| {
        camera.project(rect, [
            if i & 1 == 0 { min[0] } else { max[0] },
            if i & 2 == 0 { min[1] } else { max[1] },
            if i & 4 == 0 { min[2] } else { max[2] },
        ])
    };
    for a in 0..8usize {
        for bit in [1, 2, 4] {
            if a & bit == 0 {
                segment(draw, corner(a), corner(a | bit), 1.5, argb);
            }
        }
    }
}

/// Le trait de la bulle vers son point, et le point.
fn bubble_link(draw: &mut dyn DrawContext, anchor: [f32; 2], corner: [f32; 2]) {
    segment(draw, anchor, corner, 1.0, 0xC06B_7FD7);
    draw.fill([anchor[0] - 2.0, anchor[1] - 2.0, 4.0, 4.0], 0xFF6B_7FD7);
}
