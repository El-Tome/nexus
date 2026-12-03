//! Le contenu des tutoriels 3D : une liste de scènes par sujet. Les textes ont une clé de
//! traduction (`nexus.tuto.…`) et leur version française par défaut.

use std::sync::OnceLock;

use super::script::{BLUE, Block, GREEN, ORANGE, RED, Scene, Step, Tutorial, block, facing, line, tr};

/// Tous les tutoriels, construits une fois.
pub fn all() -> &'static [Tutorial] {
    static ALL: OnceLock<Vec<Tutorial>> = OnceLock::new();
    ALL.get_or_init(|| vec![network(), switch(), ports(), rack(), fabricator(), automate(), scheduler(), wifi(), distance()])
}

/// Le tutoriel qu'ouvre cet objet, s'il y en a un.
#[cfg(test)]
pub fn for_item(item: &str) -> Option<usize> {
    all().iter().position(|tutorial| tutorial.items.contains(&item))
}

/// Le tutoriel qu'ouvre l'objet de clé `key`, s'il y en a un.
pub fn for_key(host: &dyn mod_api::ClientHost, key: mod_api::ItemKey) -> Option<usize> {
    let of = |id: &str| mod_api::Identifier::parse(id).ok().and_then(|id| host.item_key(&id));
    all().iter().position(|tutorial| tutorial.items.iter().any(|id| of(id) == Some(key)))
}

const CABLE: &str = "nexus:copper_cable_1";
const DRIVE: &str = "nexus:desktop_drive";
const PC: &str = "nexus:desktop_pc";

fn network() -> Tutorial {
    let start = Scene {
        title: tr("nexus.tuto.network.start", "Démarrer un réseau"),
        floor: [7, 5],
        steps: vec![
            Step::new(50).show([block([1, 1, 2], DRIVE)]).text(
                tr(
                    "nexus.tuto.network.drive",
                    "Le lecteur de bureau range les objets sur 2 disquettes ou CD. Il suffit pour démarrer.",
                ),
                [1, 1, 2],
            ),
            Step::new(60)
                .show(line([2, 1, 2], [4, 1, 2], CABLE))
                .show([block([5, 1, 2], PC)])
                .outline([1, 1, 2], [5, 1, 2], BLUE)
                .text(
                    tr(
                        "nexus.tuto.network.join",
                        "Câbles et appareils qui se touchent forment un réseau : tout son stock est partagé.",
                    ),
                    [3, 1, 2],
                ),
            Step::new(70).items("minecraft:iron_ingot", &[[1, 1, 2], [5, 1, 2]]).text(
                tr(
                    "nexus.tuto.network.pc",
                    "Le PC de bureau montre tout le stock : on y range et on y prend les objets.",
                ),
                [5, 1, 2],
            ),
            Step::new(70).show([block([1, 1, 1], "nexus:ups_1")]).text(
                tr(
                    "nexus.tuto.network.energy",
                    "L'énergie (FE) d'un autre mod entre par le lecteur, le PC, la baie, un switch ou un onduleur. L'onduleur garde une réserve.",
                ),
                [1, 1, 1],
            ),
        ],
    };
    let range = Scene {
        title: tr("nexus.tuto.network.range", "La portée du cuivre"),
        floor: [9, 3],
        steps: vec![
            Step::new(50)
                .show([block([0, 1, 1], DRIVE)])
                .show(line([1, 1, 1], [3, 1, 1], CABLE))
                .outline([0, 1, 1], [0, 1, 1], GREEN)
                .text(
                    tr(
                        "nexus.tuto.network.length",
                        "Le cuivre a une longueur max (16, 32 ou 64 blocs selon son niveau), comptée depuis l'origine la plus proche.",
                    ),
                    [2, 1, 1],
                ),
            Step::new(60)
                .show([block([4, 1, 1], "nexus:switch_1")])
                .show(line([5, 1, 1], [7, 1, 1], CABLE))
                .outline([4, 1, 1], [4, 1, 1], GREEN)
                .text(
                    tr(
                        "nexus.tuto.network.origin",
                        "Une origine relance le compte : un switch, une baie, un PC ou un lecteur de bureau. Un port, non.",
                    ),
                    [4, 1, 1],
                ),
            Step::new(70)
                .hide([[4, 1, 1]])
                .show([super::script::Block { pos: [4, 1, 1], id: CABLE, props: Vec::new() }])
                .show((5..=7).map(|x| super::script::Block { pos: [x, 1, 1], id: CABLE, props: vec![("out_of_range", "true")] }))
                .outline([5, 1, 1], [7, 1, 1], RED)
                .text(
                    tr(
                        "nexus.tuto.network.red",
                        "Au-delà, le câble s'allume en rouge et ne transmet plus. Rien ne casse : remettez une origine ou un meilleur câble.",
                    ),
                    [6, 1, 1],
                ),
        ],
    };
    Tutorial {
        id: "network",
        icon: PC,
        items: &[
            PC,
            DRIVE,
            CABLE,
            "nexus:copper_cable_2",
            "nexus:copper_cable_3",
            "nexus:ups_1",
            "nexus:ups_2",
            "nexus:floppy_disk_1",
            "nexus:floppy_disk_2",
            "nexus:floppy_disk_3",
            "nexus:cd_1",
            "nexus:cd_2",
            "nexus:cd_3",
        ],
        title: tr("nexus.tuto.network", "Le réseau"),
        scenes: vec![start, range],
    }
}

fn ports() -> Tutorial {
    let import = Scene {
        title: tr("nexus.tuto.ports.import", "Le port d'entrée"),
        floor: [6, 4],
        steps: vec![
            Step::new(50)
                .show([block([1, 1, 1], DRIVE), block([2, 1, 1], CABLE)])
                .show([facing([3, 1, 1], "nexus:import_port_1", "up"), block([3, 2, 1], "minecraft:barrel")])
                .text(
                    tr(
                        "nexus.tuto.ports.import.place",
                        "Posé contre un inventaire (ici un tonneau), le port d'entrée en aspire les objets vers le réseau.",
                    ),
                    [3, 1, 1],
                ),
            Step::new(80).items("minecraft:cobblestone", &[[3, 2, 1], [3, 1, 1], [2, 1, 1], [1, 1, 1]]).text(
                tr(
                    "nexus.tuto.ports.import.filter",
                    "Vide, son filtre prend tout. « Seulement » n'accepte que les objets de ses 9 cases ; « Tout sauf » les refuse.",
                ),
                [3, 2, 1],
            ),
            Step::new(60).outline([3, 1, 1], [3, 1, 1], ORANGE).text(
                tr(
                    "nexus.tuto.ports.import.idle",
                    "Il ne consomme de l'énergie que quand il déplace quelque chose. Trois niveaux : seule la vitesse change.",
                ),
                [3, 1, 1],
            ),
        ],
    };
    let export = Scene {
        title: tr("nexus.tuto.ports.export", "Le port de sortie"),
        floor: [6, 4],
        steps: vec![
            Step::new(50)
                .show([block([1, 1, 1], DRIVE), block([2, 1, 1], CABLE)])
                .show([facing([3, 1, 1], "nexus:export_port_1", "up"), block([3, 2, 1], "minecraft:barrel")])
                .text(
                    tr(
                        "nexus.tuto.ports.export.place",
                        "Le port de sortie pousse vers l'inventaire voisin les objets de ses cases, à tour de rôle.",
                    ),
                    [3, 1, 1],
                ),
            Step::new(80).items("minecraft:iron_ingot", &[[1, 1, 1], [2, 1, 1], [3, 1, 1], [3, 2, 1]]).text(
                tr(
                    "nexus.tuto.ports.export.modes",
                    "Clic droit sur une case : l'objet exact, tout son mod (@) ou un de ses tags (#).",
                ),
                [3, 2, 1],
            ),
            Step::new(70).outline([3, 1, 1], [3, 1, 1], GREEN).text(
                tr(
                    "nexus.tuto.ports.export.order",
                    "Option « Commander » : ce qui manque dans le réseau est fabriqué, une pile au plus, s'il sait le faire.",
                ),
                [3, 1, 1],
            ),
        ],
    };
    Tutorial {
        id: "ports",
        icon: "nexus:import_port_1",
        items: &[
            "nexus:import_port_1",
            "nexus:import_port_2",
            "nexus:import_port_3",
            "nexus:export_port_1",
            "nexus:export_port_2",
            "nexus:export_port_3",
        ],
        title: tr("nexus.tuto.ports", "Les ports"),
        scenes: vec![import, export],
    }
}

fn fabricator() -> Tutorial {
    let scene = Scene {
        title: tr("nexus.tuto.fabricator.scene", "Fabriquer automatiquement"),
        floor: [7, 5],
        steps: vec![
            Step::new(60)
                .show([block([1, 1, 2], PC), block([2, 1, 2], "nexus:rack"), block([2, 1, 1], "nexus:creative_ups")])
                .outline([2, 1, 2], [2, 1, 2], BLUE)
                .text(
                    tr(
                        "nexus.tuto.fabricator.compute",
                        "Il faut un serveur de calcul dans une baie : ses processeurs mènent les lots, sa RAM garde les commandes.",
                    ),
                    [2, 1, 2],
                ),
            Step::new(70).text(
                tr(
                    "nexus.tuto.fabricator.program",
                    "Onglet Programmes du PC : posez une recette, puis « Écrire » la range sur une clé USB.",
                ),
                [1, 1, 2],
            ),
            Step::new(60)
                .show(line([3, 1, 2], [4, 1, 2], CABLE))
                .show([block([5, 1, 2], "nexus:fabricator_1")])
                .outline([5, 1, 2], [5, 1, 2], GREEN)
                .text(
                    tr(
                        "nexus.tuto.fabricator.key",
                        "Rangez la clé dans un fabricateur : le réseau sait maintenant fabriquer cet objet.",
                    ),
                    [5, 1, 2],
                ),
            Step::new(80)
                .items("minecraft:oak_log", &[[2, 1, 2], [3, 1, 2], [4, 1, 2], [5, 1, 2]])
                .items("minecraft:oak_planks", &[[5, 2, 2], [3, 2, 2], [2, 2, 2]])
                .text(
                    tr(
                        "nexus.tuto.fabricator.craft",
                        "Onglet Craft : choisissez l'objet et la quantité, « Calculer », puis « Lancer ». Les lots partent au fabricateur.",
                    ),
                    [1, 1, 2],
                ),
            Step::new(60).show([block([5, 1, 1], "nexus:fabricator_1"), block([5, 1, 3], "nexus:fabricator_1")]).text(
                tr(
                    "nexus.tuto.fabricator.more",
                    "Une recette d'établi tourne sur n'importe quel fabricateur du réseau : ajoutez-en pour aller plus vite.",
                ),
                [5, 1, 3],
            ),
        ],
    };
    Tutorial {
        id: "fabricator",
        icon: "nexus:fabricator_1",
        items: &["nexus:fabricator_1", "nexus:fabricator_2", "nexus:fabricator_3", "nexus:usb_key", "nexus:compute_server"],
        title: tr("nexus.tuto.fabricator", "L'autocraft"),
        scenes: vec![scene],
    }
}

fn automate() -> Tutorial {
    let scene = Scene {
        title: tr("nexus.tuto.automate.scene", "Servir une machine"),
        floor: [7, 5],
        steps: vec![
            Step::new(60)
                .show([block([1, 1, 2], DRIVE), block([2, 1, 2], CABLE)])
                .show([facing([3, 1, 2], "nexus:automate", "east"), facing([4, 1, 2], "minecraft:furnace", "west")])
                .text(
                    tr(
                        "nexus.tuto.automate.place",
                        "L'automate se pose contre une machine, de Minecraft ou d'un autre mod : ici, un four.",
                    ),
                    [3, 1, 2],
                ),
            Step::new(70).outline([3, 1, 2], [3, 1, 2], BLUE).text(
                tr(
                    "nexus.tuto.automate.program",
                    "Programme « machine » sur une clé USB : les ingrédients et les résultats. La clé va dans l'automate.",
                ),
                [3, 1, 2],
            ),
            Step::new(90)
                .items("minecraft:raw_iron", &[[3, 1, 2], [3, 2, 2], [4, 2, 2]])
                .items("minecraft:coal", &[[3, 1, 2], [3, 1, 1], [4, 1, 1], [4, 1, 2]])
                .outline([4, 1, 2], [4, 1, 2], ORANGE)
                .text(
                    tr(
                        "nexus.tuto.automate.faces",
                        "Maj + clic sur un ingrédient choisit sa face : le minerai par le dessus, le charbon par le côté.",
                    ),
                    [4, 2, 2],
                ),
            Step::new(70).items("minecraft:iron_ingot", &[[4, 1, 2], [3, 1, 2], [2, 1, 2], [1, 1, 2]]).text(
                tr(
                    "nexus.tuto.automate.back",
                    "Les résultats reviennent au réseau. Un lot part entier ou pas du tout : rien ne reste dans l'automate.",
                ),
                [2, 1, 2],
            ),
        ],
    };
    Tutorial {
        id: "automate",
        icon: "nexus:automate",
        items: &["nexus:automate"],
        title: tr("nexus.tuto.automate", "L'automate"),
        scenes: vec![scene],
    }
}

fn rack() -> Tutorial {
    let rack = Scene {
        title: tr("nexus.tuto.rack.scene", "La baie et ses serveurs"),
        floor: [6, 4],
        steps: vec![
            Step::new(60)
                .show([block([2, 1, 1], "nexus:rack"), block([3, 1, 1], "nexus:ups_1"), block([1, 1, 1], PC)])
                .outline([2, 1, 1], [2, 1, 1], BLUE)
                .text(
                    tr(
                        "nexus.tuto.rack.slots",
                        "La baie reçoit des serveurs, posés dans son écran : stockage, calcul, réseau ou onduleur.",
                    ),
                    [2, 1, 1],
                ),
            Step::new(70).items("nexus:hard_drive_1", &[[2, 3, 1], [2, 1, 1]]).text(
                tr(
                    "nexus.tuto.rack.storage",
                    "Serveur de stockage : 4 disques durs ou SSD (8 pour l'avancé). Un support retiré garde son contenu.",
                ),
                [2, 1, 1],
            ),
            Step::new(70).items("nexus:processor_basic", &[[2, 3, 1], [2, 1, 1]]).text(
                tr(
                    "nexus.tuto.rack.compute",
                    "Serveur de calcul : 2 processeurs, dont les cœurs mènent les lots, et 4 barrettes de RAM pour la taille des commandes.",
                ),
                [2, 1, 1],
            ),
            Step::new(60).show([block([2, 1, 2], "nexus:large_rack")]).text(
                tr(
                    "nexus.tuto.rack.large",
                    "La grande baie a 8 emplacements. Les baies d'un même réseau additionnent leurs serveurs.",
                ),
                [2, 1, 2],
            ),
        ],
    };
    let heat = Scene {
        title: tr("nexus.tuto.rack.heat", "La chaleur"),
        floor: [6, 4],
        steps: vec![
            Step::new(70)
                .show([block([1, 1, 1], PC), block([2, 1, 1], "nexus:rack"), block([3, 1, 1], "nexus:ups_1")])
                .outline([2, 1, 1], [2, 1, 1], RED)
                .text(
                    tr(
                        "nexus.tuto.rack.hot",
                        "Le matériel haut de gamme chauffe la baie : dès 70 °C ses serveurs ralentissent, à 90 °C ils s'arrêtent, sans dégât.",
                    ),
                    [2, 1, 1],
                ),
            Step::new(70)
                .show([block([2, 1, 2], "nexus:exchanger")])
                .outline([2, 1, 2], [2, 1, 2], BLUE)
                .text(
                    tr(
                        "nexus.tuto.rack.exchanger",
                        "Collé à la baie, l'échangeur la refroidit avec 4 modules : ventilateur, radiateur, ventirad, pompe, watercooling.",
                    ),
                    [2, 1, 2],
                ),
            Step::new(60).text(
                tr(
                    "nexus.tuto.rack.status",
                    "Le watercooling demande une pompe. La température de chaque baie s'affiche dans l'onglet État du PC.",
                ),
                [1, 1, 1],
            ),
        ],
    };
    Tutorial {
        id: "rack",
        icon: "nexus:rack",
        items: &[
            "nexus:rack",
            "nexus:large_rack",
            "nexus:storage_server",
            "nexus:advanced_storage_server",
            "nexus:hard_drive_1",
            "nexus:hard_drive_2",
            "nexus:hard_drive_3",
            "nexus:ssd_1",
            "nexus:ssd_2",
            "nexus:ssd_3",
            "nexus:processor_basic",
            "nexus:processor_standard",
            "nexus:processor_advanced",
            "nexus:processor_pro",
            "nexus:processor_server",
            "nexus:processor_endgame",
            "nexus:ram_512mb",
            "nexus:ram_2gb",
            "nexus:ram_8gb",
            "nexus:ram_32gb",
            "nexus:ups_module_1",
            "nexus:ups_module_2",
            "nexus:exchanger",
            "nexus:fan",
            "nexus:radiator",
            "nexus:cpu_cooler",
            "nexus:pump",
            "nexus:watercooling",
        ],
        title: tr("nexus.tuto.rack", "La baie"),
        scenes: vec![rack, heat],
    }
}

/// Un bloc de faisceau venu de `from`, qui continue vers `to` (ou s'arrête), d'épaisseur
/// `size` (4 à 1).
fn bundle(pos: [i32; 3], from: &'static str, to: Option<&'static str>, size: &'static str) -> Block {
    Block { pos, id: "nexus:bundle", props: vec![("from", from), ("size", size), ("to", to.unwrap_or("none"))] }
}

fn switch() -> Tutorial {
    let fiber = Scene {
        title: tr("nexus.tuto.switch.fiber", "Fibre et switch"),
        floor: [8, 4],
        steps: vec![
            Step::new(60)
                .show([block([1, 1, 1], "nexus:rack")])
                .show(line([2, 1, 1], [4, 1, 1], "nexus:fiber_1"))
                .show([block([5, 1, 1], "nexus:switch_1")])
                .text(
                    tr(
                        "nexus.tuto.switch.fiber.text",
                        "La fibre n'a pas de longueur max. Seuls les switchs, les baies et les antennes s'y branchent.",
                    ),
                    [3, 1, 1],
                ),
            Step::new(60)
                .show(line([6, 1, 1], [6, 1, 2], CABLE))
                .show([block([6, 1, 3], PC)])
                .outline([5, 1, 1], [5, 1, 1], GREEN)
                .text(
                    tr(
                        "nexus.tuto.switch.copper",
                        "Le switch relie la fibre au cuivre, et le cuivre repart de lui pour toute sa longueur.",
                    ),
                    [5, 1, 1],
                ),
        ],
    };
    let bundles = Scene {
        title: tr("nexus.tuto.switch.bundle", "Le faisceau"),
        floor: [8, 5],
        steps: vec![
            Step::new(60)
                .show([block([1, 1, 2], "nexus:switch_1")])
                .show([
                    bundle([2, 1, 2], "west", Some("east"), "4"),
                    bundle([3, 1, 2], "west", Some("east"), "4"),
                    bundle([4, 1, 2], "west", Some("east"), "3"),
                    bundle([5, 1, 2], "west", Some("east"), "3"),
                    bundle([6, 1, 2], "west", None, "2"),
                ])
                .text(
                    tr(
                        "nexus.tuto.switch.bundle.place",
                        "Un faisceau sort d'un switch : il se pose en une seule ligne, sans ramification, 64 blocs au plus.",
                    ),
                    [4, 1, 2],
                ),
            Step::new(70)
                .show([block([3, 1, 1], "nexus:fabricator_1"), block([5, 1, 3], "nexus:fabricator_1")])
                .outline([3, 1, 1], [3, 1, 1], BLUE)
                .outline([5, 1, 3], [5, 1, 3], BLUE)
                .text(
                    tr(
                        "nexus.tuto.switch.bundle.strands",
                        "Chaque appareil collé prend un brin (8, 24 ou 48 selon le switch), à lui seul : le faisceau s'amincit après lui.",
                    ),
                    [5, 1, 3],
                ),
        ],
    };
    Tutorial {
        id: "switch",
        icon: "nexus:switch_1",
        items: &[
            "nexus:switch_1",
            "nexus:switch_2",
            "nexus:switch_3",
            "nexus:bundle",
            "nexus:fiber_1",
            "nexus:fiber_2",
        ],
        title: tr("nexus.tuto.switch", "Switch, fibre et faisceau"),
        scenes: vec![fiber, bundles],
    }
}

fn scheduler() -> Tutorial {
    let scene = Scene {
        title: tr("nexus.tuto.scheduler.scene", "Des règles « quand … alors … »"),
        floor: [6, 5],
        steps: vec![
            Step::new(60)
                .show([block([1, 1, 2], DRIVE), block([2, 1, 2], CABLE), block([3, 1, 2], "nexus:scheduler")])
                .text(
                    tr(
                        "nexus.tuto.scheduler.rules",
                        "Le planificateur tient jusqu'à 16 règles, écrites dans son écran, vérifiées chaque seconde.",
                    ),
                    [3, 1, 2],
                ),
            Step::new(70).text(
                tr(
                    "nexus.tuto.scheduler.when",
                    "Quand : le niveau d'un objet, un intervalle, un signal redstone, l'énergie ou la chaleur du réseau.",
                ),
                [3, 1, 2],
            ),
            Step::new(70)
                .show([facing([3, 1, 3], "nexus:export_port_1", "south"), block([3, 1, 4], "minecraft:barrel")])
                .outline([3, 1, 3], [3, 1, 3], ORANGE)
                .text(
                    tr(
                        "nexus.tuto.scheduler.then",
                        "Alors : lancer une commande, émettre un signal redstone, couper (P-) ou faire tourner (P+) les ports qui le touchent.",
                    ),
                    [3, 1, 3],
                ),
            Step::new(60)
                .show([Block { pos: [4, 1, 2], id: "minecraft:redstone_lamp", props: vec![("lit", "true")] }])
                .text(
                    tr(
                        "nexus.tuto.scheduler.signal",
                        "Une règle « signal » fait émettre au planificateur un signal de 15 par toutes ses faces, tant qu'elle est vraie.",
                    ),
                    [4, 1, 2],
                ),
        ],
    };
    Tutorial {
        id: "scheduler",
        icon: "nexus:scheduler",
        items: &["nexus:scheduler"],
        title: tr("nexus.tuto.scheduler", "Le planificateur"),
        scenes: vec![scene],
    }
}

fn wifi() -> Tutorial {
    let scene = Scene {
        title: tr("nexus.tuto.wifi.scene", "Le terminal dans la poche"),
        floor: [7, 5],
        steps: vec![
            Step::new(60)
                .show([block([1, 1, 2], PC), block([2, 1, 2], CABLE), block([3, 1, 2], "nexus:access_point_1")])
                .outline([3, 1, 2], [3, 1, 2], BLUE)
                .text(
                    tr(
                        "nexus.tuto.wifi.range",
                        "La borne Wi-Fi couvre 32, 64 ou 128 blocs autour d'elle, selon son niveau. Plusieurs bornes s'ajoutent.",
                    ),
                    [3, 1, 2],
                ),
            Step::new(70).items("nexus:smartphone", &[[1, 3, 2], [1, 1, 2]]).text(
                tr(
                    "nexus.tuto.wifi.link",
                    "Clic droit sur le PC avec le smartphone : il se lie au réseau et recharge sa batterie.",
                ),
                [1, 1, 2],
            ),
            Step::new(70).text(
                tr(
                    "nexus.tuto.wifi.use",
                    "Clic droit dans le vide : le terminal du réseau s'ouvre, partout où une de ses bornes vous couvre.",
                ),
                [3, 1, 2],
            ),
            Step::new(60).show([block([1, 1, 3], "nexus:phone_charger")]).text(
                tr(
                    "nexus.tuto.wifi.charger",
                    "Le chargeur recharge le smartphone qu'on y pose, sur l'énergie du réseau.",
                ),
                [1, 1, 3],
            ),
        ],
    };
    Tutorial {
        id: "wifi",
        icon: "nexus:smartphone",
        items: &[
            "nexus:smartphone",
            "nexus:access_point_1",
            "nexus:access_point_2",
            "nexus:access_point_3",
            "nexus:phone_charger",
        ],
        title: tr("nexus.tuto.wifi", "Wi-Fi et smartphone"),
        scenes: vec![scene],
    }
}

fn distance() -> Tutorial {
    let satellite = Scene {
        title: tr("nexus.tuto.distance.satellite", "Entre deux dimensions"),
        floor: [8, 3],
        steps: vec![
            Step::new(60)
                .show([block([1, 1, 1], "nexus:rack"), block([1, 2, 1], "nexus:satellite_antenna")])
                .show([block([5, 1, 1], "minecraft:netherrack"), block([6, 1, 1], "minecraft:netherrack")])
                .show([block([6, 2, 1], "nexus:rack"), block([6, 3, 1], "nexus:satellite_antenna")])
                .text(
                    tr(
                        "nexus.tuto.distance.antennas",
                        "Une antenne satellite de chaque côté, chacune sur un réseau qui a un serveur réseau dans une baie.",
                    ),
                    [1, 2, 1],
                ),
            Step::new(70).items("minecraft:iron_ingot", &[[6, 3, 1], [6, 4, 1], [1, 4, 1], [1, 2, 1]]).text(
                tr(
                    "nexus.tuto.distance.join",
                    "Onglet Partage du PC : « Inviter » d'un côté, puis « Rejoindre » avec le code depuis l'autre dimension.",
                ),
                [3, 1, 1],
            ),
            Step::new(70).text(
                tr(
                    "nexus.tuto.distance.stock",
                    "Chaque terminal voit et prend le stock de l'autre côté, et l'autocraft y trouve ses ingrédients.",
                ),
                [6, 3, 1],
            ),
            Step::new(60).text(
                tr(
                    "nexus.tuto.distance.power",
                    "Liées, les antennes consomment 128 FE par tick et gardent leur chunk chargé.",
                ),
                [1, 2, 1],
            ),
        ],
    };
    let friends = Scene {
        title: tr("nexus.tuto.distance.friends", "Partager avec un ami"),
        floor: [8, 3],
        steps: vec![
            Step::new(60)
                .show([block([1, 1, 1], PC), block([2, 1, 1], "nexus:rack")])
                .show([block([5, 1, 1], "nexus:rack"), block([6, 1, 1], PC)])
                .text(
                    tr(
                        "nexus.tuto.distance.friends.link",
                        "Deux réseaux avec chacun un serveur réseau se relient : « Inviter », puis « Rejoindre » avec le code.",
                    ),
                    [2, 1, 1],
                ),
            Step::new(70).items("minecraft:oak_log", &[[2, 1, 1], [2, 2, 1], [5, 2, 1], [5, 1, 1]]).text(
                tr(
                    "nexus.tuto.distance.friends.share",
                    "Chacun choisit ce qu'il partage : des objets (lecture ou écriture, avec plafond), des cœurs, des machines.",
                ),
                [5, 1, 1],
            ),
            Step::new(60).text(
                tr(
                    "nexus.tuto.distance.friends.cut",
                    "« Couper » arrête tout ; les lots déjà partis finissent, rien ne se perd. Le journal garde trace de tout.",
                ),
                [1, 1, 1],
            ),
        ],
    };
    Tutorial {
        id: "distance",
        icon: "nexus:satellite_antenna",
        items: &["nexus:satellite_antenna", "nexus:network_server"],
        title: tr("nexus.tuto.distance", "Longue distance et partage"),
        scenes: vec![satellite, friends],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chaque scène a des étapes, chaque bloc est d'un mod connu, et aucun texte ne manque.
    #[test]
    fn every_tutorial_is_complete() {
        for tutorial in all() {
            assert!(!tutorial.scenes.is_empty(), "{}", tutorial.id);
            assert!(!tutorial.items.is_empty(), "{}", tutorial.id);
            for scene in &tutorial.scenes {
                assert!(scene.total() > 0, "{}", scene.title.key);
                for step in &scene.steps {
                    for block in &step.show {
                        assert!(block.id.starts_with("nexus:") || block.id.starts_with("minecraft:"), "{}", block.id);
                        assert!(block.pos[1] >= 1, "{} : au-dessus du sol", block.id);
                        assert!(block.pos[0] < scene.floor[0] && block.pos[2] < scene.floor[1], "{} : sur le sol", block.id);
                    }
                    if let Some((text, _)) = step.text {
                        assert!(text.key.starts_with("nexus.tuto.") && !text.fr.is_empty());
                    }
                }
            }
        }
    }

    #[test]
    fn an_item_opens_at_most_one_tutorial() {
        let mut seen = std::collections::HashSet::new();
        for tutorial in all() {
            for item in tutorial.items {
                assert!(seen.insert(*item), "{item} ouvre deux tutoriels");
            }
        }
        assert_eq!(for_item("nexus:automate").map(|index| all()[index].id), Some("automate"));
    }
}
