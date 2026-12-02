# Nexus — conception technique

Ce document couvre le « comment » : plateforme Horizon, architecture multithread, configuration, API et feuille de route. Le « quoi » (règles du jeu) est dans `spec.md`, les décisions dans `../NEXUS_BRIEF.md`.

## Objectifs techniques

- Tenir 1 000 000 de types d'objets et 10 000 machines sans dépasser 2 ms par tick serveur (cible à valider par benchmark).
- Tout le travail lourd (partage de la bande passante, planification de craft, recherche, tri) hors du thread principal.
- Toutes les valeurs (bandes passantes, vitesses des machines, capacités, chaleur, recettes) réglables en config et en data pack.
- Une API stable pour les addons.
- Hors périmètre v1 : compatibilité avec les addons Java d'AE2, déplacement de volumes de blocs (façon spatial IO), fluides d'autres mods tant qu'Horizon n'a pas d'API de fluides commune.

## Plateforme Horizon

Nexus est un **mod de code natif** (pas WASM) : c'est le seul moyen d'avoir des threads, de la mémoire partagée et, si besoin un jour, la « native route ».

Bases (doc officielle https://playhorizon.dev/docs/mod-code et /make-a-mod) :

- Un mod de code est un crate Rust dont la racine implémente `mod_api::Hooks`, marqué `#[mod_api::horizon_mod]`. Il dépend de `horizon-mod-api`, jamais des crates du jeu.
- Hooks serveur → `ServerHost`, hooks client → `ClientHost` ; appeler la mauvaise API ne compile pas.
- **Parts** (comportement des blocs, objets, entités), **Attachments** (données sur joueur, entité, block entity, chunk, niveau), **Capabilities** (objets, fluides, énergie entre blocs).
- Mod épinglé à un build (`[native]` dans `horizon-mod.toml`) ; `cargo horizon-mod fits` / `update` signalent les ruptures.
- Création : `cargo horizon-mod new nexus --template native` (Rust ≥ 1.95). Build : `horizon-launcher native-build . --instance "<instance>" --trust-native-code`.

Vérifié dans le code et la doc de mods d'Horizon (clone https://github.com/rdbtCVS/horizon, commit `8c402229` du 30 novembre 2026) :

| Sujet | Résultat | Où lire |
| --- | --- | --- |
| Threads | Un mod natif peut lancer ses propres workers (la doc le prévoit pour le travail lent). Hooks `&self`, `Send + Sync` ; une instance de mod sert le thread client et le thread serveur en même temps ; le `Host` n'existe que pendant un hook. Donc : workers calculent, thread de jeu applique. Ne jamais tenir un verrou pendant un appel au Host qui peut redéclencher un hook du mod. | `docs/modding/src/concepts/hooks-and-the-host.md`, `concepts/load-phases.md` |
| Crates externes | Autorisées (rayon, dashmap, arc-swap…) avec versions exactes et SHA-256 dans le `Cargo.lock` du mod, généré par `horizon-launcher native-lock`. Les types de crates crates.io ne sont pas interchangeables avec ceux du SDK. | `how-to/native-mods/01-the-mods-crate.md` |
| Écrans | Types de menus déclarés par le mod (1 à 256 slots, 0 à 256 valeurs synchronisées), écran propre au mod, hooks de rendu et d'entrée (souris, clavier, texte tapé), mode plein écran, découpage pour listes qui défilent. `MenuPart` pour les règles de slots. | `how-to/content-mods.md` (Menu types), `how-to/client/screens.md`, `how-to/client/screen-clipping.md`, `concepts/capabilities/menu-slots.md` |
| Réseau client ↔ serveur | Paquets typés (`PayloadCodec`) sur des canaux enregistrés. | `how-to/client/networking.md` |
| Énergie | Capacité `ENERGY` (équivalent `Capabilities.Energy.BLOCK` de NeoForge), montants `u32`, transferts dans des transactions (`move_energy`). `ITEM_ENERGY` pour les objets. `r.block_energy(&block, ModEnergyBuffer)` pour un buffer simple. | `concepts/capabilities/block-energy.md` |
| Objets et fluides | Capacités `ITEMS` (`ResourceHandler<ItemResource>`) et fluides, transactionnelles. Un mod peut déclarer sa propre capacité (utile pour `nexus-api`). | `concepts/capabilities.md`, `concepts/capabilities/own-capability.md`, `concepts/transactions.md` |
| Persistance et ticks | `AttachmentType<T>` avec codec ; hooks `block_entity_tick`, `level_tick_pre/post`, tâches planifiées (`host.schedule_task`). | `concepts/attachments.md`, `how-to/world/delayed-tasks.md` |

À vérifier en prototype : fluidité d'un écran dessiné à la main avec des milliers d'objets ; rendu du faisceau qui s'amincit (modèles dynamiques) ; chargement forcé de chunks pour la fibre longue distance (`parts/tickets.rs` dans `horizon-mod-api`).

Si une API manque : issue `mod API: …` sur horizon-rust/horizon.

## Architecture

Nexus sépare strictement ce qui touche au monde (thread de tick) de ce qui calcule (workers) : les workers lisent un instantané immuable et renvoient des résultats que le thread de tick applique en une passe.

```mermaid
flowchart LR
    subgraph Tick["Serveur · thread de tick"]
        B["Blocs Nexus (Parts, Capabilities)<br/>câbles, supports et ports du monde"] --> T["File de transactions<br/>applique les écritures dans un ordre fixe"]
        T --> S["Publication de l'instantané<br/>immuable (Arc), un par changement"]
    end
    subgraph Workers["Serveur · workers (threads)"]
        P["Planificateur de craft"]
        G["Topologie et bande passante"]
        I["Index et ports E/S"]
    end
    S -- lecture --> Workers
    Workers -- résultats --> T
    S -- deltas réseau --> C["Client : PC / smartphone<br/>tri et recherche locaux"]
    Tick -- sauvegarde --> D["Attachments Horizon<br/>supports et état du réseau"]
```

La file de transactions est le seul point d'écriture : c'est elle qui garantit qu'aucun objet n'est dupliqué ou perdu, quel que soit le nombre de threads.

**Modèle de données**

- `ResourceKey` : identifiant `u32` internalisé d'un type (objet + composants), partagé par tout le réseau.
- `Medium` (support) : famille (disquette, CD, disque dur, SSD), niveau, capacité, types max, contenu en `HashMap<ResourceKey, u128>` ; persisté par Attachment sur le serveur ou le lecteur qui le contient.
- `Grid` : graphe des nœuds, câbles et switchs, avec la bande passante de chaque lien, la longueur de cuivre depuis chaque origine (switch, baie, PC ou lecteur de bureau, par le plus court chemin), les ancrages qui portent l'identifiant (baies, PC), l'énergie et la chaleur.
- `CraftJob` : plan, réservations, progression et essais restants pour les crafts à probabilité ; reprend au rechargement du monde.

**Persistance** : chaque support s'écrit avec le bloc qui le contient, donc une sauvegarde ne réécrit que les supports modifiés depuis la précédente.

## Multithreading

Règle de base : le thread de tick ne fait que lire un instantané et appliquer des changements déjà calculés ; tout calcul coûteux part sur des workers.

1. **Inventaire du réseau, index par shards** : quantités par type réparties en N shards (N = 2 × cœurs par défaut), `dashmap` ou équivalent ; clés internalisées en `u32` ; les supports gardent leur propre stockage, l'index n'est qu'un agrégat mis à jour de façon incrémentale.
2. **Lectures sans blocage** : instantané immuable publié à chaque tick via `arc-swap` ; les écritures passent par la file de transactions, appliquée en une passe dans un ordre déterministe.
3. **Autocraft** : calcul de l'arbre sur un pool `rayon`, mémoïsation, budget de temps ; réservation atomique au lancement (sinon replanification) ; chaque cœur des serveurs de calcul avance indépendamment, seules ses insertions/extractions passent par la file.
4. **Topologie** : poser ou casser un câble marque le réseau « sale » ; topologie (composantes, longueurs de cuivre, arbre de routage) et partage max-min recalculés sur un worker, l'ancien état reste actif jusqu'au nouveau. Fait au jalon 0 : `Compute::Threads` lance le calcul sur un thread dès 4 096 câbles et appareils (topologie) ou 64 machines au travail (partage) ; en dessous, il reste immédiat. Le thread de tick ne fait que des opérations proportionnelles aux transferts : chaque transfert garde son support, l'index des types (`Holders`) trouve un support sans parcourir le réseau, et les choix de support sont plafonnés à 1 024 par tick.
5. **Ports** : regroupés par réseau et par chunk, traités par lots, cadence adaptative ; l'accès aux inventaires externes reste sur le thread de tick, la décision « quoi déplacer » est pré-calculée.
6. **Terminal côté client** : le serveur envoie des deltas (type, quantité) ; tri et recherche floue sur un index client.
7. **Garde-fous** : budget de temps par tick, mode mono-thread déterministe pour le débogage et les tests (`Compute::Inline`, par défaut dans le moteur), métriques par commande. En mode threads, un état ne change qu'au tick : une lecture n'applique jamais un résultat de worker.

## Configuration

| Couche | Format et emplacement | Qui la modifie | Exemples de clés |
| --- | --- | --- | --- |
| Performances | `config/nexus/performance.toml`, rechargeable à chaud | Admin serveur | `threads.workers`, `tick.budget_ms`, `index.shards`, `crafting.plan_timeout_ms`, `io.adaptive_interval` |
| Équilibrage | `config/nexus/balance.toml` + surcharge par data pack | Créateur de modpack | `cables.tiers[]` (bande passante, longueur max), `machines.*` (vitesse, bande passante), `media.tiers[]` (capacité, types), `heat.*`, `energy.cost_per_device`, `wifi.range` |
| Contenu | Data pack `data/nexus/` (JSON) | Créateur de modpack | Recettes, nouveaux supports, processeurs, modules d'échangeur, types de ressources |
| Par monde | Commande `/nexus config` + Attachment de niveau | Admin en jeu | Quotas de craft par joueur, règles de partage entre joueurs |

- Valeurs par défaut = section 13 de `spec.md`.
- La règle 1 objet = 1 Mo (stockage, RAM) n'est pas réglable : c'est elle qui rend les capacités comparables entre elles. La bande passante est une grandeur à part, réglée par câble et par machine.
- Schéma validé au démarrage ; clé inconnue = avertissement, pas d'erreur bloquante.
- Préréglages : `preset = "standard" | "expert" | "casual"` (pas encore fait).
- La config d'équilibrage est envoyée au client à la connexion (infobulles justes). Pas encore fait : le client n'affiche encore aucune valeur d'équilibrage.

**Équilibrage, tel que codé au jalon 1** (`src/engine/config.rs` pour la lecture, `src/config.rs` pour le branchement au jeu) :

- **Clés** : des clés à points, une par champ de `Balance` : `copper.tier_1.bandwidth`, `switch.tier_2.ports`, `bundle.max_length`, `media.hard_drive.tier_3.capacity`, `port.tier_1.speed`, `pc.power.idle`, `energy.buffer`… La liste complète, avec les valeurs par défaut, est dans le fichier écrit au premier lancement. Toutes les valeurs sont des entiers.
- **Fichier** : `config/nexus/balance.toml`, config Horizon de type `Server`. Un monde peut avoir le sien dans `serverconfig/nexus/balance.toml`. Écrit au premier lancement avec chaque clé en commentaire : une ligne laissée en commentaire suit la valeur par défaut du mod, même quand celle-ci change d'une version à l'autre. Relu dès qu'il est enregistré (Horizon regarde sa date une fois par seconde).
- **Data packs** : des fichiers JSON dans `data/<espace de noms>/nexus/balance/`, avec les mêmes clés, imbriquées (`{"copper": {"tier_1": {"bandwidth": 20}}}`) ou à points (`{"copper.tier_1.bandwidth": 20}`). Relus à `/reload`. Un fichier mal formé est ignoré en entier ; dans un fichier lisible, seule la valeur fautive l'est.
- **Priorité** : valeurs par défaut, puis le fichier, puis les data packs dans l'ordre de leurs identifiants (espace de noms, puis nom de fichier). Pour une même clé, la dernière valeur l'emporte. Entre deux packs qui fournissent le même fichier, c'est l'ordre des packs du jeu qui choisit, comme pour toute donnée.
- **Avertissements** : dans le journal du serveur, avec le fichier et la ligne. Chaque valeur qui change y est notée (`équilibrage : clé = valeur (avant : …)`). `/nexus balance` liste les valeurs qui diffèrent du défaut.
- **TOML** : seule une partie est lue (tables, clés à points, tables en ligne, entiers avec `_`, `0x`, `0o` et `0b`). Les tableaux, textes, booléens, nombres à virgule et dates sont reconnus pour être signalés. Le mod n'ajoute pas de crate pour autant : le lecteur fait 300 lignes et ses tests couvrent les cas.

## API pour addons

Crate séparé `nexus-api`, versionné indépendamment :

- `ResourceType` : déclarer un type stockable (énergie, gaz, mana) avec ses unités.
- `NetworkDevice` : un bloc d'un autre mod rejoint le réseau (vitesse et bande passante de machine, énergie, inventaire exposé).
- Machines d'autres mods utilisables comme cibles d'automate sans code spécifique.
- Événements : commande lancée, terminée, échouée ; stock franchissant un seuil.

Distribution : registre officiel Horizon (`.hmod`). Licence à décider ; aucun asset d'AE2 réutilisé.

**Version 1.0, codée** (`src/nexus_api/`) : la capacité de bloc `nexus:network` (trait `NexusNetwork`) sur chaque appareil. Elle donne le stock, l'énergie, ranger et sortir, les objets fabricables, lancer, suivre et annuler une commande. Les machines des autres mods servent déjà sans code, par `ITEMS`. Restent pour une 1.x : `ResourceType` (autres ressources que les objets), `NetworkDevice` (blocs d'autres mods dans le réseau), et les événements, à remplacer d'ici là par un suivi des commandes.

## Feuille de route

Chaque jalon est livrable et testable seul ; on passe au suivant une fois la porte franchie.

| Jalon | Contenu | Porte |
| --- | --- | --- |
| 0 · Moteur serveur | Câbles cuivre, lecteur de bureau, disquettes, partage de la bande passante, énergie, file de transactions, commandes `/nexus` de debug | 1 M types et 10 000 machines sous le budget de tick (benchmark) |
| 1 · Premier jouable | PC de bureau, switch à faisceau, fibre, baie et serveur de stockage, CD et disques durs, ports E/S, config | Écran du PC fluide avec des milliers d'objets |
| 2 · Autocraft | Programmes, serveur de calcul, fabricateur, automates, crafts à probabilité, planificateur | Zéro duplication ou perte d'objet en fuzzing |
| 3 · Grande base | Smartphone et Wi-Fi, chaleur et échangeur, onduleur, SSD, partage entre amis | Trois modpacks de test jouables de bout en bout |
| 4 · Écosystème | Antenne satellite, `nexus-api` 1.0, guide pour les modpacks, publication au registre Horizon | — |

## Risques

| Risque | Parade |
| --- | --- |
| API Horizon qui casse entre builds | Rester sur `mod_api`, éviter la native route ; CI avec `cargo horizon-mod fits` |
| Bugs de concurrence (duplication, perte) | Toutes les écritures par la file de transactions ; tests de propriété et fuzzing ; mode mono-thread de référence |
| Refined Storage déjà porté sur Horizon | Se distinguer par l'identité matériel informatique, la simplicité et les perfs |
| Volume de travail | Jalons jouables tôt ; API ouverte pour les addons |

Questions ouvertes : nom « Nexus » libre dans le registre ? licence du code et des assets ? valeurs de départ à valider en jeu.
