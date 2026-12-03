//! Les tutoriels 3D : des scènes scriptées, étape par étape. Rien ici ne touche au jeu : les
//! scènes sont des données, et le temps d'une scène se calcule en ticks (20 par seconde).
//!
//! Une scène pose un sol, puis chaque étape fait apparaître des blocs (ils tombent en place),
//! en retire, affiche une bulle de texte accrochée à un point de la scène, et des marques :
//! un contour coloré autour de blocs, ou des objets qui circulent le long d'un chemin.

/// Un texte : sa clé de traduction et le texte français, si la clé manque.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tr {
    pub key: &'static str,
    pub fr: &'static str,
}

pub const fn tr(key: &'static str, fr: &'static str) -> Tr {
    Tr { key, fr }
}

/// Un bloc d'une scène : sa position (le sol est en y = 0), son identifiant et ses propriétés.
/// Les câbles prennent leurs connexions tout seuls, d'après leurs voisins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub pos: [i32; 3],
    pub id: &'static str,
    pub props: Vec<(&'static str, &'static str)>,
}

pub fn block(pos: [i32; 3], id: &'static str) -> Block {
    Block { pos, id, props: Vec::new() }
}

/// Un bloc orienté (`facing`).
pub fn facing(pos: [i32; 3], id: &'static str, side: &'static str) -> Block {
    Block { pos, id, props: vec![("facing", side)] }
}

/// Une ligne de câbles de `from` à `to` (inclus), sur un seul axe.
pub fn line(from: [i32; 3], to: [i32; 3], id: &'static str) -> Vec<Block> {
    let axis = (0..3).find(|&axis| from[axis] != to[axis]).unwrap_or(0);
    let (low, high) = (from[axis].min(to[axis]), from[axis].max(to[axis]));
    (low..=high)
        .map(|value| {
            let mut pos = from;
            pos[axis] = value;
            block(pos, id)
        })
        .collect()
}

/// Une marque d'une étape.
#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    /// Un contour autour de la boîte `min`–`max` (en blocs), de couleur ARGB.
    Outline { min: [f32; 3], max: [f32; 3], argb: u32 },
    /// Des objets qui circulent le long d'un chemin, en boucle.
    Items { item: &'static str, path: Vec<[f32; 3]> },
}

/// Couleurs des contours.
pub const BLUE: u32 = 0xFF55_AAFF;
pub const GREEN: u32 = 0xFF55_DD77;
pub const ORANGE: u32 = 0xFFFF_AA33;
pub const RED: u32 = 0xFFFF_5555;

/// Une étape : ce qui change à son début, et ce qu'elle montre pendant `ticks`.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub ticks: u32,
    pub show: Vec<Block>,
    pub hide: Vec<[i32; 3]>,
    /// La bulle de texte, accrochée à un point de la scène (en blocs).
    pub text: Option<(Tr, [f32; 3])>,
    pub marks: Vec<Mark>,
}

impl Step {
    pub fn new(ticks: u32) -> Self {
        Step { ticks, show: Vec::new(), hide: Vec::new(), text: None, marks: Vec::new() }
    }

    pub fn show(mut self, blocks: impl IntoIterator<Item = Block>) -> Self {
        self.show.extend(blocks);
        self
    }

    pub fn hide(mut self, positions: impl IntoIterator<Item = [i32; 3]>) -> Self {
        self.hide.extend(positions);
        self
    }

    /// La bulle, accrochée au centre du bloc `pos`.
    pub fn text(mut self, text: Tr, pos: [i32; 3]) -> Self {
        self.text = Some((text, center(pos)));
        self
    }

    /// Un contour autour des blocs de `from` à `to` (inclus).
    pub fn outline(mut self, from: [i32; 3], to: [i32; 3], argb: u32) -> Self {
        let min = [0, 1, 2].map(|axis| from[axis].min(to[axis]) as f32);
        let max = [0, 1, 2].map(|axis| from[axis].max(to[axis]) as f32 + 1.0);
        self.marks.push(Mark::Outline { min, max, argb });
        self
    }

    /// Des objets `item` qui passent par le centre de chacun des blocs `path`.
    pub fn items(mut self, item: &'static str, path: &[[i32; 3]]) -> Self {
        self.marks.push(Mark::Items { item, path: path.iter().map(|&pos| center(pos)).collect() });
        self
    }
}

/// Le centre d'un bloc.
pub fn center(pos: [i32; 3]) -> [f32; 3] {
    pos.map(|value| value as f32 + 0.5)
}

/// Une scène : un titre, un sol de `floor` blocs (largeur en x, profondeur en z), des étapes.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub title: Tr,
    pub floor: [i32; 2],
    pub steps: Vec<Step>,
}

/// Le bloc du sol, en damier.
pub const FLOOR: [&str; 2] = ["minecraft:smooth_stone", "minecraft:polished_andesite"];

/// Combien de ticks un bloc met à tomber en place.
pub const APPEAR_TICKS: u32 = 8;

/// D'où tombe un bloc qui apparaît, en blocs.
pub const APPEAR_HEIGHT: f32 = 1.5;

impl Scene {
    /// La durée de la scène, en ticks.
    pub fn total(&self) -> u32 {
        self.steps.iter().map(|step| step.ticks).sum()
    }

    /// Le tick où commence l'étape `index`.
    pub fn step_start(&self, index: usize) -> u32 {
        self.steps.iter().take(index).map(|step| step.ticks).sum()
    }

    /// L'étape en cours au tick `tick`, et le tick dans cette étape. Après la fin, la dernière.
    pub fn step_at(&self, tick: u32) -> (usize, u32) {
        let mut start = 0;
        for (index, step) in self.steps.iter().enumerate() {
            if tick < start + step.ticks {
                return (index, tick - start);
            }
            start += step.ticks;
        }
        let last = self.steps.len().saturating_sub(1);
        (last, self.steps.get(last).map_or(0, |step| step.ticks))
    }

    /// Les blocs posés à l'étape `index` (le sol compris), avec l'étape où chacun est apparu
    /// (`None` pour le sol).
    pub fn blocks_at(&self, index: usize) -> Vec<(Block, Option<usize>)> {
        let mut blocks: Vec<(Block, Option<usize>)> = Vec::new();
        for x in 0..self.floor[0] {
            for z in 0..self.floor[1] {
                blocks.push((block([x, 0, z], FLOOR[((x + z) % 2) as usize]), None));
            }
        }
        for (at, step) in self.steps.iter().enumerate().take(index + 1) {
            blocks.retain(|(block, _)| !step.hide.contains(&block.pos));
            for shown in &step.show {
                blocks.retain(|(block, _)| block.pos != shown.pos);
                blocks.push((shown.clone(), Some(at)));
            }
        }
        blocks
    }

    /// La hauteur de la scène, en blocs : son plus haut bloc, ou le plus haut objet qui y
    /// circule. Trois au moins.
    pub fn height(&self) -> f32 {
        let mut height: f32 = 3.0;
        for step in &self.steps {
            for block in &step.show {
                height = height.max(block.pos[1] as f32 + 1.0);
            }
            for mark in &step.marks {
                if let Mark::Items { path, .. } = mark {
                    for point in path {
                        height = height.max(point[1] + 0.5);
                    }
                }
            }
        }
        height
    }

    /// Le centre de la scène : le milieu du sol, à mi-hauteur de ce qu'elle montre.
    pub fn middle(&self) -> [f32; 3] {
        [self.floor[0] as f32 / 2.0, self.height() / 2.0, self.floor[1] as f32 / 2.0]
    }
}

/// Un tutoriel : son identifiant, l'objet de son icône, les objets qui l'ouvrent (maintenir W
/// dessus dans l'inventaire), son titre et ses scènes.
#[derive(Clone, Debug, PartialEq)]
pub struct Tutorial {
    pub id: &'static str,
    pub icon: &'static str,
    pub items: &'static [&'static str],
    pub title: Tr,
    pub scenes: Vec<Scene>,
}

/// Les connexions d'un câble ou d'une fibre posé en `pos` parmi `blocks`, vers chaque voisin
/// qui s'y branche (spec 1.2) ; `None` pour un autre bloc. Ordre : nord, est, sud, ouest,
/// haut, bas.
pub fn links(id: &str, pos: [i32; 3], blocks: &[&Block]) -> Option<[bool; 6]> {
    const SIDES: [[i32; 3]; 6] = [[0, 0, -1], [1, 0, 0], [0, 0, 1], [-1, 0, 0], [0, 1, 0], [0, -1, 0]];
    let joins: fn(&str) -> bool = if id.starts_with("nexus:copper_cable") {
        // Le cuivre se branche sur tout appareil de Nexus, jamais sur la fibre ni le faisceau.
        |other| other.starts_with("nexus:") && !other.starts_with("nexus:fiber") && other != "nexus:bundle"
    } else if id.starts_with("nexus:fiber") {
        // La fibre ne relie que switchs, baies et antennes.
        |other| {
            other.starts_with("nexus:fiber")
                || other.starts_with("nexus:switch")
                || matches!(other, "nexus:rack" | "nexus:large_rack" | "nexus:satellite_antenna")
        }
    } else {
        return None;
    };
    Some(SIDES.map(|[dx, dy, dz]| {
        let neighbour = [pos[0] + dx, pos[1] + dy, pos[2] + dz];
        blocks.iter().any(|block| block.pos == neighbour && joins(block.id))
    }))
}

pub const SIDE_NAMES: [&str; 6] = ["north", "east", "south", "west", "up", "down"];

/// Comment on regarde une scène : son centre, la rotation (degrés, sens antihoraire vu du
/// dessus), l'inclinaison du dessus vers soi (degrés) et les pixels par bloc. Les mêmes
/// conventions que `SceneView` d'Horizon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub center: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub scale: f32,
}

impl Camera {
    /// Le point de l'écran (pixels du GUI) où se trouve `point`, pour une scène dessinée dans
    /// `rect` (x0, y0, x1, y1). La projection d'Horizon est orthographique : le centre au
    /// milieu du cadre, l'est à gauche quand rien n'est tourné, le haut vers le haut.
    pub fn project(&self, rect: [f32; 4], point: [f32; 3]) -> [f32; 2] {
        let middle = [(rect[0] + rect[2]) / 2.0, (rect[1] + rect[3]) / 2.0];
        let v = [point[0] - self.center[0], point[1] - self.center[1], point[2] - self.center[2]];
        let (sin_yaw, cos_yaw) = self.yaw.to_radians().sin_cos();
        let x1 = v[0] * cos_yaw + v[2] * sin_yaw;
        let z1 = -v[0] * sin_yaw + v[2] * cos_yaw;
        let (sin_pitch, cos_pitch) = (-self.pitch).to_radians().sin_cos();
        let y2 = v[1] * cos_pitch - z1 * sin_pitch;
        [middle[0] - self.scale * x1, middle[1] - self.scale * y2]
    }
}

/// Où en est un objet qui circule sur `path` (polyligne), à `distance` blocs du départ
/// (en boucle).
pub fn along(path: &[[f32; 3]], distance: f32) -> Option<[f32; 3]> {
    let segments: Vec<f32> = path.windows(2).map(|pair| length(pair[0], pair[1])).collect();
    let total: f32 = segments.iter().sum();
    if path.is_empty() || total <= 0.0 {
        return path.first().copied();
    }
    let mut left = distance.rem_euclid(total);
    for (pair, segment) in path.windows(2).zip(&segments) {
        if left <= *segment {
            let t = if *segment > 0.0 { left / segment } else { 0.0 };
            return Some([0, 1, 2].map(|axis| pair[0][axis] + (pair[1][axis] - pair[0][axis]) * t));
        }
        left -= segment;
    }
    path.last().copied()
}

/// La longueur d'une polyligne, en blocs.
pub fn path_length(path: &[[f32; 3]]) -> f32 {
    path.windows(2).map(|pair| length(pair[0], pair[1])).sum()
}

fn length(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Coupe `text` en lignes d'au plus `width` pixels, selon `measure`.
pub fn wrap(text: &str, width: f32, measure: impl Fn(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split(' ') {
            let candidate = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if !line.is_empty() && measure(&candidate) > width {
                lines.push(std::mem::take(&mut line));
                line = word.to_owned();
            } else {
                line = candidate;
            }
        }
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene() -> Scene {
        Scene {
            title: tr("t", "t"),
            floor: [3, 2],
            steps: vec![
                Step::new(20).show([block([0, 1, 0], "nexus:rack")]),
                Step::new(30).show(line([1, 1, 0], [2, 1, 0], "nexus:copper_cable_1")),
                Step::new(10).hide([[2, 1, 0]]),
            ],
        }
    }

    #[test]
    fn a_scene_counts_its_ticks_step_by_step() {
        let scene = scene();
        assert_eq!(scene.total(), 60);
        assert_eq!(scene.step_start(2), 50);
        assert_eq!(scene.step_at(0), (0, 0));
        assert_eq!(scene.step_at(25), (1, 5));
        assert_eq!(scene.step_at(59), (2, 9));
        // Après la fin, la scène reste sur sa dernière étape.
        assert_eq!(scene.step_at(500), (2, 10));
    }

    #[test]
    fn blocks_build_up_and_go_away_step_by_step() {
        let scene = scene();
        let at = |index| -> Vec<([i32; 3], Option<usize>)> {
            scene.blocks_at(index).into_iter().filter(|(_, at)| at.is_some()).map(|(block, at)| (block.pos, at)).collect()
        };
        assert_eq!(scene.blocks_at(0).len(), 6 + 1, "le sol de 3 × 2, puis la baie");
        assert_eq!(at(1), vec![([0, 1, 0], Some(0)), ([1, 1, 0], Some(1)), ([2, 1, 0], Some(1))]);
        assert_eq!(at(2), vec![([0, 1, 0], Some(0)), ([1, 1, 0], Some(1))]);
    }

    #[test]
    fn cables_link_to_their_nexus_neighbours_only() {
        let blocks = [
            block([0, 1, 0], "nexus:rack"),
            block([1, 1, 0], "nexus:copper_cable_1"),
            block([1, 1, 1], "minecraft:chest"),
            block([2, 1, 0], "nexus:fiber_1"),
            block([1, 1, -1], "nexus:desktop_pc"),
        ];
        let refs: Vec<&Block> = blocks.iter().collect();
        // Le cuivre en (1, 1, 0) : la baie à l'ouest et le PC au nord ; ni le coffre ni la fibre.
        assert_eq!(links("nexus:copper_cable_1", [1, 1, 0], &refs), Some([true, false, false, true, false, false]));
        // La fibre : la baie non (elle n'est pas voisine), le cuivre non plus.
        assert_eq!(links("nexus:fiber_1", [2, 1, 0], &refs), Some([false; 6]));
        assert_eq!(links("nexus:rack", [0, 1, 0], &refs), None);
    }

    #[test]
    fn the_projection_follows_horizons_scene_view() {
        let rect = [0.0, 0.0, 100.0, 60.0];
        let camera = Camera { center: [0.5, 0.5, 0.5], yaw: 0.0, pitch: 0.0, scale: 20.0 };
        assert_eq!(camera.project(rect, [0.5, 0.5, 0.5]), [50.0, 30.0]);
        // Rien de tourné : l'est à gauche, le haut vers le haut de l'écran.
        assert!(camera.project(rect, [1.5, 0.5, 0.5])[0] < 50.0);
        assert!(camera.project(rect, [0.5, 1.5, 0.5])[1] < 30.0);
        // Incliné, le sud (plus loin) remonte à l'écran.
        let tilted = Camera { pitch: 30.0, ..camera };
        assert!(tilted.project(rect, [0.5, 0.5, 1.5])[1] < 30.0);
        // Un quart de tour : l'est vient vers soi, donc au centre en x.
        let turned = Camera { yaw: 90.0, ..camera };
        assert!((turned.project(rect, [1.5, 0.5, 0.5])[0] - 50.0).abs() < 1e-3);
    }

    #[test]
    fn items_loop_along_their_path() {
        let path = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 0.0, 1.0]];
        assert_eq!(path_length(&path), 3.0);
        assert_eq!(along(&path, 1.0), Some([1.0, 0.0, 0.0]));
        assert_eq!(along(&path, 2.5), Some([2.0, 0.0, 0.5]));
        assert_eq!(along(&path, 4.0), Some([1.0, 0.0, 0.0]), "en boucle");
    }

    #[test]
    fn text_wraps_at_the_width() {
        let lines = wrap("un deux trois quatre", 9.0, |text| text.chars().count() as f32);
        assert_eq!(lines, vec!["un deux", "trois", "quatre"]);
    }
}
