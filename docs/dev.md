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

## En jeu (jalon 0)

- **Blocs** : `nexus:copper_cable_1` à `_3`, `nexus:desktop_drive`. Un câble hors de portée a un cœur rouge (propriété d'état `out_of_range`, tenue à jour par `src/indicators.rs`). **Objets** : `nexus:floppy_disk_1` à `_3`. Pas encore de recettes : on les prend dans l'onglet créatif « Nexus » (`data/nexus/horizon/creative_tab/nexus.json`, 2ᵉ page des onglets) ou avec `/give`. Un nouvel objet doit être ajouté à cet onglet.
- **Disquettes** : clic droit sur un lecteur avec une disquette en main pour l'insérer, clic droit main vide pour éjecter la dernière. Une disquette éjectée, ou tombée d'un lecteur cassé, garde son contenu.
- **Énergie** : le lecteur accepte l'énergie de n'importe quel mod (capacité `ENERGY`). Sans mod d'énergie, `/nexus energy <pos> <FE>` remplit la réserve (opérateur).
- **Commandes** :
  - `/nexus stock <pos>` : le stock du réseau ;
  - `/nexus info <pos>` : le réseau, l'énergie, les supports, les transferts avec leur vitesse et leur bande passante ; la longueur de cuivre sur un câble ;
  - `/nexus insert <pos> <objet> <quantité>` : de l'inventaire du joueur vers le réseau ;
  - `/nexus extract <pos> <objet> <quantité>` : du réseau vers l'inventaire du joueur.

## Benchmark de la porte du jalon 0

```sh
cargo +1.99.1 bench -p nexus-engine --bench tick
```

Le réseau du benchmark (`src/engine/benches/tick.rs`) : 10 000 lecteurs de bureau sur 100 rangées de cuivre 3, reliées par une seule colonne, et 1 M types sur des SSD. Toutes les machines passent par la colonne : c'est le pire cas pour le partage. Le budget est de 2 ms par tick sur le thread de tick, jugé sur le pire tick.

Mesures du 2 décembre 2026 (Apple M4 Pro, profil release) :

| Situation | Tick (médiane) | Tick (pire) | Worker |
| --- | --- | --- | --- |
| Au repos | 0,1 µs | 0,1 µs | topologie 11 ms |
| 1 000 machines au travail | 93 µs | 130 µs | partage 3 ms |
| 10 000 machines au travail | 0,37 ms | 0,46 ms | partage 23 à 26 ms |
| 10 000 machines qui démarrent au même tick | — | 1,3 ms | |
| Câble cassé ou reposé, 10 000 machines au travail | — | 1,1 ms | topologie 12 ms, partage 26 ms |

`/nexus stock` sur 1 M types prend 40 ms : c'est une commande, pas un calcul de tick.

En mode `Compute::Threads` (celui du jeu), le résultat d'un worker s'applique au premier tick où il est prêt. Le mode `Compute::Inline` (par défaut dans le moteur, et dans les tests) calcule tout sur place et reste déterministe. Le test de conservation tourne dans les deux modes.

## Jalon 0 : fermé

Tout le cahier des charges du jalon 0 est fait (voir `NEXUS_BRIEF.md`), et la porte (benchmark ci-dessus) passe. Prochaine étape : le jalon 1 (PC de bureau, switch, baie).
