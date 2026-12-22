# Développer Nexus

## Organisation

| Dossier | Contenu |
| --- | --- |
| `src/engine/` | Le moteur (crate `nexus-engine`) : réseau, bande passante, supports, énergie, sauvegarde. Rust pur, sans dépendance au jeu. |
| `src/` | Le mod : blocs, énergie, disquettes, sauvegarde par Attachment, commandes `/nexus`. Relie le jeu au moteur. |
| `assets/`, `data/` | Blocs, objets, modèles, traductions, loot, tags. |
| `docs/` | `spec.md` (règles), `conception.md` (architecture), ce fichier. |

## Installation d'Horizon

Le dépôt officiel `horizon-rust/horizon` est inaccessible depuis fin novembre 2026. Horizon est donc installé en « version développeur », depuis le fork `rdbtCVS/horizon` cloné dans `~/Dev/modMC/horizon` (commit `8c402229`). Les étapes suivent `docs/modding/src/how-to/native-mods/07-local-developer-builds.md` du fork.

Le mod est épinglé sur ce commit, et son SDK est construit localement dans `~/Dev/modMC/horizon/.local/sdk-client`. Quand le dépôt officiel reviendra, il faudra repasser sur une Nightly publiée avec `cargo horizon-mod update`.

## Commandes

```sh
# Tests du moteur (rapides, sans le jeu)
cargo +1.99.1 test -p nexus-engine

# Vérifier que le mod compile contre l'API
cargo +1.99.1 check

# Compiler le mod pour l'instance « Nexus dev »
HORIZON_LAUNCHER_DEVELOPER_SDK=~/Dev/modMC/horizon/.local/sdk-client \
  ~/Dev/modMC/horizon/launcher/target/release/horizon-launcher native-build . --instance nexus-dev --trust-native-code
```

Pour que `cargo check` trouve `horizon-mod-api`, le dossier `.horizon/sdk/api` doit contenir la source de l'API. Il est ignoré par git ; on le recrée avec :

```sh
(cd ~/Dev/modMC/horizon && RUSTUP_TOOLCHAIN=1.99.1 python3 tools/sdk_api_source.py build .local/api-source)
cp -R ~/Dev/modMC/horizon/.local/api-source .horizon/sdk/api
```

## Tester en jeu

L'instance « Nexus dev » se lance depuis `Horizon.app`. Pour un test piloté par script, on lance une partie hors ligne avec le socket de contrôle, puis on utilise `horizon-ctl`. Le chemin du socket doit rester court : la limite d'un socket Unix est de 104 octets.

```sh
HORIZON_LAUNCHER_DEVELOPER_OFFLINE=1 ~/Dev/modMC/horizon/launcher/target/release/horizon-launcher \
  play --instance nexus-dev --world NexusTest --creative \
  --arg --control --arg --control-socket --arg /tmp/nexus-ctl.sock &
CTL="$HOME/Library/Application Support/horizon-launcher/versions/<native-…>/horizon-ctl"
"$CTL" --socket /tmp/nexus-ctl.sock wait-ready
"$CTL" --socket /tmp/nexus-ctl.sock command "nexus info -32 68 -9"
"$CTL" --socket /tmp/nexus-ctl.sock messages
```

Les `eprintln!` du mod n'arrivent pas dans le journal du jeu. Côté serveur, on écrit avec `log::info`, `log::warn` ou `log::error` (`src/log.rs`) : les lignes attendent dans une file que le tick du monde vide, car `console_log` n'est permis qu'une fois le monde ouvert. Elles sortent dans `logs/latest.log`, préfixées `[nexus]`. Côté client, il n'y a pas de journal où écrire.

Pièges des tests scriptés : `tp` ne pose pas le joueur sur un bloc, il tombe s'il n'y a rien dessous et un écran ouvert se ferme dès qu'il est trop loin (prévoir un plancher). `click-at X Y [right]` prend des pixels d'interface : à l'échelle 4, un écran de 176 × 166 a son coin en (232, 97) sur une fenêtre de 2560 × 1440. `place` clique la face d'un voisin solide : contre un coffre, il ouvre le coffre au lieu de poser.

## Tester sous Windows

On développe sur le Mac et on joue sur un PC Windows du réseau local, qui n'a pas d'outils de développement. Le PC lit le dossier `~/Dev/modMC/nexus-windows` par le partage SMB `modMC` (`\\192.168.1.16\modMC\nexus-windows`).

- **Le dossier** : Horizon `8c402229` compilé pour Windows (`Horizon/`, avec les ressources de Minecraft déjà préparées dans `Horizon/.local`), un monde de départ (`game/`), `base.txt` (le commit d'Horizon du jeu de base), `VERSION.txt` et les scripts de `scripts/windows/`.
- **`scripts/windows.sh`** met le dossier à jour après un changement, en une demi-minute environ :
  1. `scripts/pack.sh` construit les mods pour le Mac.
  2. L'espace de build du lanceur est recompilé pour `x86_64-pc-windows-gnu`, contre le SDK Windows. Le lanceur sert de wrapper rustc, avec le plan rustc du Mac pointé sur les bibliothèques Windows.
  3. Les DLL, `native-mods.json` (noms en `.dll`, sha256) et `horizon-native-mods/` sont remplacés.
  - Pendant l'étape 3, un fichier `MAJ-EN-COURS` fait attendre `Jouer.bat`.
- **L'espace de build** du lanceur dépend du chemin du pack, pas de son contenu : un autre build depuis `$TMPDIR/nexus-pack` (avec LOI, par exemple) l'écrase. Quand la version de Nexus était déjà construite (« Up to date »), le script le voit et force une recompilation pour le Mac.
- **`Jouer.bat`**, côté Windows, se lance depuis le partage ou d'une copie sur le Bureau :
  - il recopie le jeu dans `%LOCALAPPDATA%\nexus-windows` par `robocopy`. Le jeu de base n'est recopié que si `base.txt` a changé ; le reste à chaque lancement, seulement ce qui a changé ;
  - il pose le monde de départ dans l'instance `%APPDATA%\horizon\instances\mon-horizon` s'il y manque ;
  - il lance le jeu avec `HORIZON_HOME` sur l'instance, comme le lanceur le fait.
- **Prérequis sur le Mac** : rustup 1.99.1 avec la cible `x86_64-pc-windows-gnu`, MinGW (`brew install mingw-w64`) et le SDK Windows dans `~/Dev/modMC/horizon/.local/sdk-client-win`.
  - Le SDK se construit avec une copie de `tools/prebuilt_game_cross.py` qui lit `HORIZON_SDK_TARGET`, gardée dans `~/Dev/modMC/horizon/.local/windows/`.
  - Le jeu de base se reconstruit avec `cargo build --release --target x86_64-pc-windows-gnu` dans le fork. Il ne change qu'avec l'épingle d'Horizon.
- **Si `pack.sh` échoue** sur « The mod tools for the … update were refused », l'instance `nexus-dev` a perdu sa version. Le lanceur prend alors la dernière Nightly installée. On la reconstruit une fois en nommant la base : `--version developer-…`, celle du champ `base` d'un `native-mods.json` de Nexus.

## En jeu

- **Blocs** : `nexus:copper_cable_1` à `_3`, `nexus:desktop_drive`. Un câble hors de portée a un cœur rouge (propriété d'état `out_of_range`, tenue à jour par `src/indicators.rs`). **Objets** : `nexus:floppy_disk_1` à `_3`. En créatif, tout est dans l'onglet « Nexus » (`data/nexus/horizon/creative_tab/nexus.json`, 2ᵉ page des onglets) ou avec `/give`. Un nouvel objet doit être ajouté à cet onglet et avoir sa recette (sauf l'onduleur créatif).
- **PC de bureau** (`nexus:desktop_pc`) : clic droit pour ouvrir le terminal. Grille du stock du réseau (9 × 6 par défaut, réglable dans Options > Mods > Nexus), recherche (`@mod` pour filtrer par mod), tri, case de dépôt à droite de la barre d'outils. Le serveur envoie le stock à l'ouverture puis ses écarts 5 fois par seconde (`src/sessions.rs`, paquet `nexus:terminal_update`) ; le client filtre et trie (`src/terminal_client.rs`).
- **Baies** (`nexus:rack`, 4 serveurs ; `nexus:large_rack`, 8) et **serveurs de stockage** (`nexus:storage_server`, 4 supports ; `nexus:advanced_storage_server`, 8) : clic droit pour ouvrir l'écran de la baie (`src/rack.rs`). L'état passe au client par les données du menu `nexus:rack` (72 valeurs).
- **Fibre** (`nexus:fiber_1` et `_2`), **switchs** (`nexus:switch_1` à `_3` : 8, 24 et 48 ports) et **faisceau** (`nexus:bundle`) : la fibre ne se branche qu'aux switchs et aux baies ; le faisceau se pose contre un switch puis bloc après bloc, et chaque appareil collé prend un brin. `/nexus info` sur un bloc de faisceau donne ses brins libres.
- **Ports** (`nexus:import_port_1` à `_3`, `nexus:export_port_1` à `_3`) : posés contre un inventaire, ils le regardent (propriété d'état `facing`). Clic droit pour l'écran (`src/port.rs`, menu `nexus:port`) : neuf cases de filtre, et pour l'entrée le bouton « Tout sauf » / « Seulement » et le clic droit objet → mod → tags. Les cases passent au client par le paquet `nexus:port_update`, l'état du port par les données du menu.
- **Supports** : disquettes, CD (`nexus:cd_1` à `_3`) et disques durs (`nexus:hard_drive_1` à `_3`). Le lecteur prend disquettes et CD ; les baies prennent tout.
- **Disquettes** : clic droit sur un lecteur avec une disquette en main pour l'insérer, clic droit main vide pour éjecter la dernière. Une disquette éjectée, ou tombée d'un lecteur cassé, garde son contenu.
- **Recettes** : à l'établi, dans `data/nexus/recipe/` (liste dans la spec, section 13). Chacune a un progrès dans `data/nexus/advancement/recipes/` qui la débloque dans le livre de recettes. Les niveaux 2 et 3 des supports se font avec un kit d'amélioration (`nexus:upgrade_kit_2` et `_3`) en `minecraft:crafting_transmute`, qui copie les composants : le contenu suit. Un data pack remplace une recette en fournissant un fichier de même chemin (`data/nexus/recipe/rack.json`).
- **Équilibrage** : `config/nexus/balance.toml` dans le dossier de l'instance (`~/Library/Application Support/horizon/instances/nexus-dev/config/`). Retirer le `#` d'une ligne pour changer sa valeur : le jeu le relit à l'enregistrement. Les avertissements (clé inconnue, valeur hors bornes) sont dans `logs/latest.log`, préfixés `[nexus]`.
- **Autocraft** (jalon 2) :
  - **Serveur de calcul** (`nexus:compute_server`) : il va dans une baie. Sa ligne dans l'écran de la baie montre 2 places de processeur, puis 4 de barrette de RAM. Processeurs : `nexus:processor_basic` à `_endgame` ; barrettes : `nexus:ram_512mb` à `_32gb`.
  - **Fabricateurs** (`nexus:fabricator_1` à `_3`) : leur écran a 9 emplacements de clés USB (`nexus:usb_key`), de vrais emplacements de conteneur. Casser le fabricateur fait tomber les clés ; le moteur n'en garde qu'une copie des programmes, relue quand les clés changent.
  - **Clés** : une clé posée seule dans l'établi redevient vierge, et son infobulle montre ce que fait son programme. On les écrit dans l'onglet programmes du PC.
  - **PC, onglets** : quatre boutons en haut à gauche, Stock (le coffre), Craft (l'établi), Programmes (la clé) et État (le comparateur).
    - Dans Stock, un objet que le réseau sait fabriquer porte un point orange, ou « + » à la place de sa quantité s'il n'y en a pas. Un clic sur un « + », ou Ctrl + clic sur un objet fabricable, ouvre Craft avec cet objet. Le bouton à gauche du tri filtre : tout (*), en stock (S), fabricable (F).
    - Dans Craft, la quantité se règle avec −64, −1, +1 et +64. « Calculer » demande le plan au serveur (sur un worker), qui renvoie ce qui sera fabriqué, pris au stock, ou ce qui manque, et la RAM. « Lancer » lance la commande.
    - Dans État : la réserve d'énergie, puis les commandes du réseau, chacune avec son état, les crafts qui lui restent et un bouton d'annulation.
    - Le serveur envoie la liste des fabricables avec le stock (`nexus:terminal_update/2`), le plan par `nexus:craft_update` et l'état par `nexus:status_update`, une fois par seconde s'il a changé. Les actions passent par les boutons du menu : 4 bits d'action et 27 bits de valeur, pour que l'identifiant reste positif.
    - Dans Programmes, un clic avec un objet le copie dans la grille d'établi fantôme, sans le prendre ; main vide, le clic vide la case.
    - Le jeu donne la recette et ses restes (`recipe_for`). « Écrire » prend une clé vierge dans l'inventaire et y rend la clé écrite.
    - La grille vit dans la session du joueur, côté serveur (`src/programs.rs`) ; le client la reçoit par le paquet `nexus:program_update`.
  - **Automate** (`nexus:automate`) : posé contre la machine d'un autre mod, il la regarde (propriété `facing`), comme un port son inventaire.
    - Ses 9 clés sont des programmes de traitement.
    - Il pousse les ingrédients d'un lot par la face de la machine qui le touche, et reprend les résultats par toutes ses cases (capacité sans face). Posé sur un four, il remplit l'entrée et vide la sortie ; le combustible reste à fournir.
    - Le bouton « Vide : oui » n'envoie un lot que dans une machine vide.
  - **Programmes de traitement** : onglet Programmes du PC, bouton « Machine ». La grille donne les ingrédients avec leurs quantités (un clic copie la pile portée, un clic droit ajoute un objet), les trois cases de droite les résultats, et le bouton de chance la probabilité (100, 75, 50, 25, 10, 5 ou 1 %).
  - **Planificateur** (`nexus:scheduler`) : 16 règles, 8 par page. Chaque ligne se lit « quand … alors … » : déclencheur (`-` éteinte, `<` sous un seuil, `>` au-dessus, `T` toutes les N secondes, `R` signal redstone reçu), objet, valeur, action (`Sig` émet un signal redstone, `Cmd` commande une quantité), quantité, et un voyant vert quand la règle est vraie. Valeurs au clic : gauche +1, droit −1, Maj ×64, Ctrl ×1000. Il émet un signal de 15 par toutes ses faces (propriété `powered`).
  - **Atelier de test** du monde NexusTest, sur la plateforme de verre vers −31 100 −22 : une baie (serveur de calcul et disque dur), un onduleur créatif, un fabricateur avec les clés bûche → planches et planches → coffre, et un PC.
- **Énergie** : le lecteur accepte l'énergie de n'importe quel mod (capacité `ENERGY`). Sans mod d'énergie, `/nexus energy <pos> <FE>` remplit la réserve (opérateur), ou un **onduleur créatif** (`nexus:creative_ups`, onglet créatif) branché sur le réseau la garde pleine en permanence.
- **Commandes** :
  - `/nexus stock <pos>` : le stock du réseau ;
  - `/nexus info <pos>` : le réseau, l'énergie, les supports, les transferts avec leur vitesse et leur bande passante ; la longueur de cuivre sur un câble ;
  - `/nexus insert <pos> <objet> <quantité>` : de l'inventaire du joueur vers le réseau ;
  - `/nexus extract <pos> <objet> <quantité>` : du réseau vers l'inventaire du joueur ;
  - `/nexus fill <pos> <types>` (opérateur) : garnit la baie visée de serveurs avancés pleins de disques durs, puis y range `types` objets de test tous différents, pour mesurer l'écran du PC.
  - `/nexus balance` : les valeurs d'équilibrage qui diffèrent du défaut (fichier de config et data packs).
  - `/nexus craft <pos> <objet> <quantité>` : calcule le plan et lance la commande tout de suite. Sinon, il donne les manques ou la raison du refus.
  - `/nexus orders <pos>` : les commandes du réseau, avec leur état et leurs étapes ; `/nexus cancel <pos> <n°>` : en annule une.
  - `/nexus spread <pos> <objet>` (opérateur) : garnit les emplacements libres de la baie visée de serveurs avancés à disquettes, chacune remplie aux trois quarts de cet objet. Un même objet se retrouve sur des dizaines de supports ; le terminal n'en montre qu'une case, avec la somme.

Les objets de `/nexus fill` sont renommés « Test 00000 », « Test 00001 »… : ce sont des types différents, chacun dans sa propre case, même quand l'icône est la même. Le terminal regroupe par type sur tous les supports du réseau : 300 diamants ordinaires répartis sur 100 disques font une seule case « 300 ».

## Benchmark de la porte du jalon 0

```sh
cargo +1.99.1 bench -p nexus-engine --bench tick
```

Le réseau du benchmark (`src/engine/benches/tick.rs`) : 10 000 lecteurs de bureau sur 100 rangées de cuivre 3, reliées par une seule colonne, et 1 M types sur des SSD rangés dans 123 grandes baies le long de la colonne (depuis le jalon 1, le lecteur de bureau ne prend plus que disquettes et CD). Toutes les machines passent par la colonne : c'est le pire cas pour le partage. Le budget est de 2 ms par tick sur le thread de tick, jugé sur le pire tick.

Mesures du 2 décembre 2026 (Apple M4 Pro, profil release), après l'étape 6 du jalon 1 (config) :

| Situation | Tick (médiane) | Tick (pire) | Worker |
| --- | --- | --- | --- |
| Au repos | 0,1 µs | 0,2 µs | topologie 14 ms |
| 1 000 machines au travail | 75 µs | 113 µs | partage 1,4 ms |
| 10 000 machines au travail | 0,36 à 0,43 ms | 0,54 ms | partage 14 à 15 ms |
| 10 000 machines qui démarrent au même tick | — | 1,2 ms | |
| Câble cassé ou reposé, 10 000 machines au travail | — | 1,3 ms | topologie 15 ms, partage 15 ms |

`/nexus stock` sur 1 M types prend 40 ms : c'est une commande, pas un calcul de tick.

**Autocraft** (jalon 2), mesuré le 2 décembre 2026 : 500 commandes de 64 planches, sur 1 000 fabricateurs niveau 3 collés en bloc et 2 048 cœurs (4 serveurs de calcul, processeurs « fin de partie »).

| Situation | Tick (médiane) | Tick (pire) |
| --- | --- | --- |
| Lancement des 500 commandes (réservation du stock) | — | 0,35 ms pour toutes |
| Premier tick : un lot part vers chacun des 1 000 fabricateurs | — | 0,41 ms |
| Jusqu'à la dernière livraison (22 ticks, 8 000 crafts) | 0,11 ms | 0,41 ms |

En mode `Compute::Threads` (celui du jeu), le résultat d'un worker s'applique au premier tick où il est prêt. Le mode `Compute::Inline` (par défaut dans le moteur, et dans les tests) calcule tout sur place et reste déterministe. Le test de conservation tourne dans les deux modes.

## Jalon 0 : fermé

Tout le cahier des charges du jalon 0 est fait (voir `NEXUS_BRIEF.md`), et la porte (benchmark ci-dessus) passe.

## Jalon 1 : fermé

Fermé le 2 décembre 2026 : les sept étapes ci-dessous sont faites, et la porte passe (l'écran du PC reste fluide avec des milliers d'objets, mesure à l'étape 1). Ordre de travail suivi, du plus risqué au plus sûr :

1. **PC de bureau, onglet stock** (fait ; porte mesurée le 2 décembre 2026 : avec 4 000 types, l'écran reste à 120 images/s, 99e centile 8,5 ms, comme sans écran, en défilant comme en tapant une recherche) : menu déclaré en data (`data/nexus/horizon/menu/`), ouvert au clic droit ; le jeu gère l'inventaire du joueur, Nexus dessine la grille, la recherche et le tri. Le serveur envoie au joueur une table des types puis des écarts (type, quantité) par paquets typés ; le client trie et cherche sur son propre thread. Retrait au clic, dépôt de la pile portée ou en maj-clic. Mesure de la porte : temps d'image avec 10 000 types.
2. **CD et disques durs** (fait) : objets supports ; le lecteur de bureau prend disquettes et CD.
3. **Baie et serveur de stockage** (fait, en un bloc de haut) : écran dessiné, clics par boutons du menu, case d'insertion ; casser une baie rend ses serveurs pleins.
4. **Ports d'entrée et de sortie** (fait) : trois niveaux, filtres (cases dessinées : Horizon n'a pas d'emplacements fantômes ; objet, mod ou tag pour l'entrée), cadence qui ralentit sans travail. Le moteur tient la cadence et choisit le travail (`src/engine/port.rs`) ; la couche de jeu lit l'inventaire visé et juge le mod et les tags (`offered` dans `src/world.rs`).
5. **Switch, faisceau et fibre** (fait ; spec 1.2 et 1.3). Le moteur suit chaque ligne de faisceau depuis son switch (`Lines` dans `src/engine/topology.rs`) ; le bloc retient le côté d'où il vient (propriété `from`, posée par `state_for_placement`), et `src/indicators.rs` reporte sur les blocs la suite (`to`), l'épaisseur (`size`) et le voyant rouge.
6. **Config** (fait ; conception, « Configuration ») : `config/nexus/balance.toml` écrit au premier lancement, relu à chaud ; data packs dans `data/<espace>/nexus/balance/*.json`, relus à `/reload`, qui l'emportent sur le fichier. Le moteur lit les deux formats et applique un nouvel équilibrage en pleine partie (`Engine::set_balance`) ; la couche de jeu tient les sources et transmet le résultat aux niveaux au tick suivant (`src/config.rs`).
7. **Recettes** (fait) : tous les objets sauf l'onduleur créatif, et les deux kits d'amélioration des supports. Vérifié en jeu à l'établi : une recette en forme (la baie), un kit, puis une disquette pleine passée au niveau 2 avec son contenu.

API d'Horizon à utiliser (lue dans la doc du fork) : `block_container` + `menu`, `BlockEntityPart::screen` / `screen_draw` / `screen_click` / `menu_button` / `menu_quick_move`, les hooks globaux `screen_*_pre` pour la grille et le clavier, `payload_handlers()` pour les paquets (pas de codec `ItemStack` : on passe par le NBT réseau).

## Jalon 2 : fermé

Fermé le 2 décembre 2026 : les huit étapes ci-dessous sont faites, et la porte passe (zéro duplication ni perte d'objet en fuzzing, étape 8). Ordre de travail suivi, du plus risqué au plus sûr :

1. **Moteur de l'autocraft** (fait ; spec 7 et 8) :
   - programmes et calcul du plan dans `src/engine/craft.rs`, en Rust pur ;
   - commandes, lots et ordonnanceur dans `src/engine/engine/orders.rs`.
   
   Le plan se calcule sur un worker en jeu, avec 250 ms au plus. Au lancement, les ingrédients passent d'un coup dans la RAM d'un serveur de calcul. Les cœurs envoient des lots aux fabricateurs, qui prennent leur bande passante comme une machine. À la fin, tout ce que la commande garde retourne au stock.
   
   Le moteur tient le compte des crafts (`Engine::crafted`). Le test aléatoire de `tests/craft.rs` vérifie qu'à tout moment, supports + commandes = départ + produits − consommés. Il le fait en lançant et en annulant des commandes, en cassant des fabricateurs, en coupant l'énergie et le réseau, et en cassant la baie.
   
   Sauvegarde au format 5 : pièces des serveurs de calcul, clés des fabricateurs et commandes, les lots repliés dans leur commande.
2. **Objets et blocs** (fait) :
   - clé USB, processeurs, barrettes de RAM ;
   - serveur de calcul ;
   - fabricateur et son écran de clés ;
   - pièces dans l'écran de la baie ;
   - leurs recettes.
   
   Vérifié en jeu : 4 bûches donnent 2 coffres en un peu plus de 6 s (fabricateur niveau 1). Casser le fabricateur fait tomber ses 2 clés, sans doublon. Une commande en cours reprend exactement où elle en était après un redémarrage : le niveau se sauvegarde dès qu'une commande avance (`TickReport::orders_changed`).
3. **PC, onglet programmes** (fait) : écrire une recette d'établi sur une clé USB vierge. Les onglets prennent la place du titre ; l'écran écrit lui-même « Inventaire ». Vérifié en jeu : une bûche dans la grille donne « 4 planches », la clé écrite fait ses planches dans un fabricateur.
4. **PC, onglets craft et état** (fait) : demander N objets, voir le plan ou les manques, confirmer ; suivre et annuler les commandes. Objets fabricables et filtre dans le stock. Vérifié en jeu : Ctrl + clic sur les coffres, quantité 2, plan « Prêt (19 Mo) » avec ses quatre lignes, commande lancée puis visible dans État ; une commande de 8 coffres annulée au bouton rend tout au stock (3 bûches déjà en planches).
5. **Automate et crafts à probabilité** (fait ; spec 7.3 et 7.5) :
   - Un lot d'automate emporte au plus 64 exécutions, et seulement si la machine prend tous les ingrédients.
   - Il est fini quand tous les résultats sont repris, ou pour un craft à probabilité, quand les ingrédients sont consommés et que rien ne sort plus depuis 2 s.
   - Le plan prévoit N ÷ p essais. Après les essais prévus, l'automate relance avec des ingrédients pris au stock, jusqu'à 3 × N ÷ p. Au-delà, la commande est « bloquée : malchance » tout de suite, et le bouton « > » de l'onglet État accorde autant d'essais que prévu au départ.
   - Les lots d'automate sont sauvegardés tels quels : leurs ingrédients sont dans la machine. Un automate cassé laisse son lot dans la machine.
   
   Tests : `tests/automate.rs`, avec une machine simulée. Vérifié en jeu : 3 minerais de fer brut cuits par un four vanilla via l'automate, lingots livrés ; une clé « 2 or brut → 1 lingot, 50 % » écrite au PC.
6. **Planificateur** (fait ; spec 9.2) :
   - Les règles s'évaluent une fois par seconde, sur le thread de tick : 16 règles par bloc ne coûtent rien.
   - L'écart des seuils est automatique : 10 % du seuil, au moins 1.
   - Une règle « commande » demande son plan (sur un worker) et le lance à l'évaluation suivante. Jamais si une commande du même objet tourne déjà dans le réseau.
   - Moteur dans `src/engine/engine/scheduler.rs`, écran dans `src/scheduler.rs`.
   
   Vérifié en jeu : « coffres sous 64 → signal » allume le bloc (`powered=true`) ; « planches sous 64 → commander 4 » commande une seule fois.
   
   Ajouté au jalon 4 : déclencheurs d'énergie (« E ») et de chaleur (« C »), actions sur les ports voisins (« P- », « P+ »).
7. **Port de sortie qui commande** (fait ; spec 9.1). Bouton « Auto oui / Auto non » de son écran. Quand un objet de ses cases manque dans le réseau et que l'inventaire visé a de la place, le port commande ce qui y tient, une pile au plus, si le réseau sait le fabriquer et qu'aucune commande de cet objet ne tourne. Le plan part sur un worker, la commande à la recherche suivante.

   Vérifié en jeu : un port tourné vers un coffre pousse les 4 planches du stock, commande 64 planches (16 bûches) et les pousse aussi ; faute de bûches, il ne recommande pas.
8. **Porte** (franchie).

   **Fuzzing** (`tests/fuzz.rs`) : un réseau complet subit des milliers d'actions au hasard. Le réseau comprend :
   - une baie avec calcul et stockage, un lecteur et deux fabricateurs ;
   - un automate devant une machine simulée qui réussit ses graines à 50 % ;
   - des ports d'entrée et de sortie, ce dernier en mode « Auto » ;
   - un planificateur et un PC.

   Les actions :
   - commandes lancées, annulées, continuées ;
   - fabricateurs et automate cassés puis reposés, baie cassée puis refaite ;
   - câble coupé, énergie coupée, CD retiré ;
   - sauvegarde relue en pleine commande ;
   - équilibrage changé.

   Après chaque action, moteur + coffres + machine = départ + crafts des fabricateurs + transformations de la machine − ce qui est sorti du jeu. 64 graines de 400 étapes, et 12 avec les calculs sur des threads ; `NEXUS_FUZZ_STATS=1` affiche ce que chaque graine a fabriqué.

   **Benchmark** : partie « Autocraft » de `benches/tick.rs`, chiffres plus bas.

## Jalon 3 : plan

Porte : trois modpacks de test jouables de bout en bout. Ordre de travail :

1. **SSD** (fait) : trois niveaux (4, 16, 64 To), recette après le disque dur, kits d'amélioration comme les autres supports.
2. **Onduleur** (fait) : bloc (100 000 puis 1 000 000 FE) et module de baie (50 000 puis 500 000 FE), qui agrandissent la réserve du réseau (spec 2). L'énergie entre par l'onduleur en bloc comme par une baie. Un module retiré emporte ce qui dépasse la capacité de la baie sans lui. Clés de config : `ups.<niveau>.capacity`, `ups_module.<niveau>.capacity`.
3. **Chaleur et échangeur** (fait ; spec 3 et 3.4) : chaleur par baie, recalculée chaque seconde (`src/engine/engine/heat.rs`). Une baie en pause compte comme sans énergie, un cas que le moteur gère déjà sans rien perdre. L'échangeur a quatre modules, recopiés depuis le conteneur du bloc. Son écran affiche la chaleur de la baie, et `/nexus info` sur une baie aussi.

   Tests : `tests/heat.rs`, et le fuzzing tire une chaleur renforcée au hasard (pauses de surchauffe dans la plupart des graines). Le benchmark autocraft coupe la chaleur : il mesure le moteur, pas l'équilibrage.
4. **Smartphone et bornes Wi-Fi** (fait ; spec 10) :
   - Moteur : bornes à trois niveaux (32, 64, 128 blocs), `Engine::access_point_for` (la borne alimentée la plus proche d'un réseau qui couvre une position) et `network_id_of`. Tests dans `tests/wifi.rs`.
   - Jeu : le terminal du PC est extrait dans `src/terminal_screen.rs`, que partagent le PC et le smartphone (`src/phone.rs`).
   - Le menu du smartphone n'a pas de bloc : il se dessine par les crochets d'écran génériques, et ses clics partent au serveur par un paquet (`nexus:phone_action`), traité au tick du niveau du joueur.
   - Le serveur ne peut pas renvoyer au client une pile posée sur sa souris dans ce menu. Les prises vont donc dans l'inventaire, et l'on range en cliquant sur une pile de l'inventaire.
   - Clés de config : `access_point.<niveau>.range` et `access_point.power.*`.
5. **Partage entre amis** (fait ; spec 11.2 et 11.3) :
   - Moteur (`src/engine/engine/sharing.rs`) : liens entre réseaux qui ont un serveur réseau ; objets partagés en lecture ou en écriture, avec plafond ; machines et cœurs prêtés ; coupure en douceur ; journal.
   - Les lectures et écritures du stock passent d'abord par le réseau, puis par ses amis : terminal, autocraft (plans, ingrédients, livraisons), et lots sur les machines prêtées.
   - Tests : `tests/sharing.rs`, dont un fuzzing de 32 graines (prises, dépôts, commandes, liens coupés et refaits, serveur retiré, sauvegarde relue) sans perte ni duplication.
   - Jeu : commandes `/nexus share` (`src/sharing.rs`). La sauvegarde passe en version 6, avec les liens.
6. **Porte** (franchie avec le mod compagnon, 3 décembre 2026) : trois modpacks de test jouables de bout en bout.
   - Faute d'autres mods de contenu Horizon, le mod compagnon `src/testkit/` (`nexus_testkit`) joue « l'autre mod ». Il est compilé à part et dépend de Nexus par `horizon-mod.toml`.
   - `scripts/pack.sh` construit les deux mods ensemble dans l'instance. Le compagnon vit sous `src/` : le lanceur refuse tout fichier `.rs` ou `.toml` ailleurs dans l'arborescence de Nexus. Rien ne le référence, donc il n'est pas compilé avec Nexus.
   - Trois modpacks, testés en jeu :
     1. **Usine** : un automate Nexus sert le broyeur de l'autre mod, qui n'expose que `ITEMS` (caillou → gravier). Une commande de 8 graviers passe de bout en bout.
     2. **Énergie** : un réseau sans onduleur créatif, alimenté par le générateur de l'autre mod, par `ENERGY`, environ 200 FE par tick.
     3. **Addon** : les commandes `/testkit stock|take|put|craft|order` passent par `nexus-api`. Stock lu, objets sortis et rangés (exacts en survie), commande lancée et suivie.
   - En créatif, la main d'un joueur « donne sans rien perdre » (règle d'Horizon) : un dépôt depuis la main n'y retire rien.
   - Le reste est vérifié comme avant : fuzzing (autocraft, chaleur, partage) et benchmark inchangé (pire tick 1,4 ms).

## Jalon 4 : plan

Contenu : antenne satellite, `nexus-api` 1.0, guide pour les modpacks, publication.

1. **Guide pour les modpacks** (fait) : `docs/modpacks.md`.
2. **`nexus-api` 1.0** (fait) : crate `src/nexus_api/` (le lanceur n'accepte que des crates sous `src/`).
   - La capacité `nexus:network` répond sur chaque appareil Nexus. Un autre mod natif lit le stock, range et sort des objets, connaît l'énergie et les objets fabricables, lance et suit des commandes.
   - Les écritures sont immédiates. Elles sont refusées dans une transaction ouverte, que Horizon ne laisse pas défaire côté mod.
   - Côté Nexus : `src/api.rs`. `/nexus api <pos>` passe par la capacité publique, comme un autre mod.
3. **Antenne satellite** (fait ; spec 11.1) :
   - Chaque dimension garde son moteur. La couche de jeu recopie chaque seconde le stock propre de l'autre côté dans une vue (`Engine::set_remote_view`), que voient les terminaux.
   - Les prises des terminaux se font sur les deux moteurs à la fois (`World::take_remote`).
   - Tests : `tests/satellite.rs` et en jeu, entre l'overworld et le Nether.
4. **Publication** (préparée, pas faite) : elle attend l'accord de l'auteur, le nom dans le registre et la licence.
5. **Reprises du jalon 3** (fait) :
   - planificateur : déclencheurs d'énergie et de chaleur, actions sur les ports voisins (tests dans `tests/scheduler.rs`, dont une baie qui se régule seule) ;
   - l'antenne satellite se branche sur la fibre ;
   - chargeur de smartphone, et recharge payée sur la réserve, sur le PC aussi (`Engine::draw_energy`) ;
   - chaleur de chaque baie dans l'onglet État du PC ;
   - consommation des serveurs (spec 13) : au repos par serveur, en activité par support et par cœur, payée chaque seconde avec la chaleur ;
   - essais max réglables par programme (spec 7.3) : clic droit sur le bouton de chance ;
   - propriété des réseaux pour le partage (le premier qui le règle), gardée dans la sauvegarde du niveau ;
   - tickets de chunk des antennes satellite liées : l'autre dimension reste chargée ;
   - smartphone dans une autre dimension, par la borne d'un réseau relié au sien par satellite ;
   - correctif : un bout de liaison satellite resté de l'autre côté pendant une coupure (niveau endormi) n'est plus doublé à la liaison suivante, sinon le stock d'en face comptait deux fois ;
   - une face par ingrédient pour l'automate (spec 7.5) : la face dans le programme ; l'automate reçoit une cible par face de sa machine (tests dans `tests/faces.rs`, et un four vanilla en jeu) ;
   - port de sortie par mod ou par tag (spec 9.1) : la couche de jeu tient les types qui répondent, le moteur les pousse après les exacts (test dans `tests/ports.rs`, et en jeu) ;
   - ports sur les objets partagés (spec 11.3) : un transfert choisit un support chez un ami quand le sien n'en a pas, dans les règles du partage ; fuzzing de partage avec des ports ;
   - onglet « Partage entre amis » du terminal (spec 11.3) : les commandes `/nexus share` à la souris, testé en jeu (inviter, rejoindre, objet, plafond, écriture, cœurs, retrait ; compte exact en survie) ;
   - autocraft entre dimensions (spec 11.1) : `request_plan_remote` compte la vue satellite, `launch_with` prend ce qui manque par un `RemoteStock` que tient la couche de jeu (les niveaux d'en face sortent un instant de la table, sous le même verrou) ; test dans `tests/satellite.rs`, et en jeu (bûches du Nether, planches dans l'Overworld) ;
   - tutoriels 3D (spec 10) : `src/tutorial/` ; `script.rs` (scènes, étapes, projection, testés), `content.rs` (les neuf tutoriels), `mod.rs` (W maintenu, écran du mod, dessin par `draw_scene_with_sections`) ; testé en jeu ;
   - textures : `scripts/textures.py` génère 42 textures de blocs et 37 d'objets (châssis gris, voyants, une couleur par niveau), et fait pointer les modèles dessus. Plus aucune texture vanilla.
