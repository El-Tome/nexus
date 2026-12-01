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

- **Blocs** : `nexus:copper_cable_1` à `_3`, `nexus:desktop_drive`. **Objets** : `nexus:floppy_disk_1` à `_3`. Pas encore de recettes : on les prend dans l'onglet créatif « Nexus » (`data/nexus/horizon/creative_tab/nexus.json`, 2ᵉ page des onglets) ou avec `/give`. Un nouvel objet doit être ajouté à cet onglet.
- **Disquettes** : clic droit sur un lecteur avec une disquette en main pour l'insérer, clic droit main vide pour éjecter la dernière. Une disquette éjectée, ou tombée d'un lecteur cassé, garde son contenu.
- **Énergie** : le lecteur accepte l'énergie de n'importe quel mod (capacité `ENERGY`). Sans mod d'énergie, `/nexus energy <pos> <FE>` remplit la réserve (opérateur).
- **Commandes** :
  - `/nexus stock <pos>` : le stock du réseau ;
  - `/nexus info <pos>` : le réseau, l'énergie, les supports, les transferts avec leur vitesse et leur bande passante ; la longueur de cuivre sur un câble ;
  - `/nexus insert <pos> <objet> <quantité>` : de l'inventaire du joueur vers le réseau ;
  - `/nexus extract <pos> <objet> <quantité>` : du réseau vers l'inventaire du joueur.

## Reste à faire pour fermer le jalon 0

- Faire tourner la topologie et le partage de la bande passante sur un worker. Pour l'instant, tout se calcule sur le thread de tick, en mode déterministe.
- Le benchmark de la porte du jalon : 1 M types et 10 000 machines sous le budget de tick.
- Le voyant rouge d'un câble hors de portée. L'information n'est visible pour l'instant que via `/nexus info`.
