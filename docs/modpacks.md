# Nexus — guide pour les modpacks

Ce guide s'adresse à qui monte un modpack avec Nexus : ce que le mod ajoute, ce qui se règle, et comment il parle aux autres mods. Les règles du jeu sont dans `spec.md` ; ce guide n'en reprend que ce qui sert à intégrer.

## Ce que Nexus ajoute

Tous les identifiants sont dans l'espace `nexus`.

| Famille | Identifiants |
| --- | --- |
| Câbles | `copper_cable_1..3`, `fiber_1..2`, `bundle` (faisceau), `switch_1..3` |
| Terminaux | `desktop_drive`, `desktop_pc`, `smartphone`, `phone_charger`, `access_point_1..3` (bornes Wi-Fi) |
| Baies et serveurs | `rack`, `large_rack`, `storage_server`, `advanced_storage_server`, `compute_server`, `network_server`, `ups_module_1..2`, `satellite_antenna` |
| Supports | `floppy_disk_1..3`, `cd_1..3`, `hard_drive_1..3`, `ssd_1..3`, `upgrade_kit_2`, `upgrade_kit_3` |
| Calcul | `processor_basic`, `_standard`, `_advanced`, `_pro`, `_server`, `_endgame` ; `ram_512mb`, `ram_2gb`, `ram_8gb`, `ram_32gb` ; `usb_key` |
| Automatisation | `import_port_1..3`, `export_port_1..3`, `fabricator_1..3`, `automate`, `scheduler` |
| Énergie et chaleur | `ups_1..2`, `exchanger`, `fan`, `radiator`, `cpu_cooler`, `pump`, `watercooling` |
| Débogage | `creative_ups` (réserve sans fond, hors recettes) |

Tous les blocs se cassent à la pioche (tag `minecraft:mineable/pickaxe`). Rien ne se perd quand on casse un bloc : supports, serveurs, clés et modules tombent au sol avec leur contenu.

## Équilibrage

Toute valeur numérique se règle de deux façons.

1. **Le fichier** `config/nexus/balance.toml`, écrit au premier lancement avec toutes les clés en commentaire et leur valeur par défaut. Retirer le `#` d'une ligne change la valeur ; le jeu relit le fichier dès qu'il est enregistré. Une clé ajoutée par une version suivante n'apparaît pas dans un fichier existant : on l'ajoute à la main, dans sa section (`[heat]` puis `multiplier = 2`).
2. **Les data packs** : `data/<espace>/nexus/balance/*.json`, relus à `/reload`, qui l'emportent sur le fichier. Les mêmes clés, en objets imbriqués :

   ```json
   {"heat": {"multiplier": 3}, "copper": {"tier_1": {"bandwidth": 20}}}
   ```

Une valeur refusée (clé inconnue, hors bornes) est ignorée avec un avertissement `[nexus]` dans `logs/latest.log`. En jeu, `/nexus balance` liste les valeurs qui diffèrent des valeurs par défaut.

| Clés | Unité | Réglage |
| --- | --- | --- |
| `copper.tier_N.bandwidth`, `.max_length` ; `fiber.tier_N.bandwidth` | Mo/s, blocs | Câbles |
| `switch.tier_N.ports`, `.bandwidth` ; `bundle.max_length` | | Switchs et faisceaux |
| `media.<floppy\|cd\|hard_drive\|ssd>.tier_N.capacity`, `.max_types` | objets, types | Supports |
| `desktop_drive.*`, `pc.*`, `port.tier_N.*`, `fabricator.tier_N.*` | `bandwidth` en Mo/s, `speed` en objets/s | Machines |
| `<appareil>.power.idle`, `.active` | FE par tick | Consommation |
| `energy.buffer` ; `ups.tier_N.capacity` ; `ups_module.tier_N.capacity` | FE | Réserves d'énergie |
| `processor.<nom>.cores`, `.lots_per_second`, `.heat` ; `ram.<taille>.capacity` | cœurs, lots/s, dixièmes de °C, Mo | Autocraft |
| `order.stall_seconds` | secondes | Délai avant « bloquée » |
| `access_point.tier_N.range` | blocs | Bornes Wi-Fi |
| `heat.enabled`, `heat.multiplier`, `heat.media.<famille>`, `heat.air` | 0/1, facteur, dixièmes de °C | Chaleur |
| `exchanger.<module>.cooling`, `.power` | dixièmes de °C, FE par tick | Échangeur |

Dans le tableau, `tier_N` va de 1 à 3 (fibre : 1 et 2 ; onduleurs : 1 et 2).

**Pour une vraie contrainte de chaleur**, montez `heat.multiplier` (2 ou 3 donnent des baies qui demandent un échangeur dès le milieu de partie). Pour s'en passer : `heat.enabled = 0`.

## Recettes

Les 70 recettes sont des recettes vanilla dans `data/nexus/recipe/<objet>.json` : 61 `crafting_shaped`, 1 `crafting_shapeless` et 8 `crafting_transmute`. Chacune se débloque par un progrès `data/nexus/advancement/recipes/<catégorie>/<objet>.json`. Un data pack qui fournit le même chemin remplace la recette.

Les 8 recettes `crafting_transmute` sont les améliorations de supports : avec un kit (`upgrade_kit_2`, `upgrade_kit_3`), le support passe au niveau suivant sans perdre son contenu, car la transmutation garde ses données.

## Compatibilité avec les autres mods

- **Objets** : les ports, les automates et le terminal passent par la capacité `ITEMS` d'Horizon. Tout bloc qui l'expose (coffre, machine d'un autre mod) se branche sans code dédié : un port le vide ou le remplit, un automate y pousse des ingrédients et en reprend les résultats.
- **Énergie** : Nexus reçoit l'énergie par la capacité `ENERGY` (équivalent FE). Elle entre par le lecteur de bureau, le PC, la baie, le switch et l'onduleur ; n'importe quel générateur ou câble d'énergie qui l'expose les alimente.
- **Machines d'autres mods** : un automate posé contre la machine pousse les ingrédients d'un programme « machine » écrit au PC, puis reprend ses résultats. Les crafts à probabilité (chance réglée sur la clé) couvrent les machines qui ne réussissent pas à chaque fois.
- **Redstone** : le planificateur émet un signal et réagit à un signal reçu.
- **`nexus-api`** : un mod natif qui dépend du crate `nexus-api` interroge n'importe quel appareil Nexus par la capacité `nexus:network`. Il lit le stock, range et sort des objets, et lance des commandes. Voir la documentation du crate (`src/nexus_api/lib.rs`).
- **Entre dimensions** : l'antenne satellite relie deux réseaux (voir `spec.md` 11.1). Ses antennes gardent leur chunk chargé par un ticket de Nexus (`nexus:satellite`).

## Commandes utiles

| Commande | Rôle |
| --- | --- |
| `/nexus info <pos>`, `/nexus stock <pos>` | Le réseau d'un appareil : appareils, énergie, chaleur, stock |
| `/nexus craft <pos> <objet> <n>`, `/nexus orders <pos>`, `/nexus cancel <pos> <n°>` | Autocraft sans passer par le PC |
| `/nexus share …` | Partage entre amis (voir `spec.md` 11.3) |
| `/nexus balance` | Les réglages qui diffèrent des valeurs par défaut |
| `/nexus energy`, `/nexus fill`, `/nexus spread` | Débogage, opérateurs seulement |

## Limites connues

- Les textures sont générées (`scripts/textures.py`) : du pixel art 16 × 16, sobre, en attendant des textures dessinées à la main. Un pack de ressources les remplace sans toucher au mod : `assets/nexus/textures/block/*.png` et `item/*.png`.
- Le partage entre amis se règle dans l'onglet « Partage entre amis » du terminal ; seul le prêt de machines passe encore par `/nexus share machine`.
- Entre dimensions, l'autocraft lancé au terminal prend ses ingrédients de l'autre côté, mais ses machines et ses cœurs restent ceux de la dimension du terminal. Les commandes lancées par un port, le planificateur ou `nexus-api` ne voient que leur dimension.
