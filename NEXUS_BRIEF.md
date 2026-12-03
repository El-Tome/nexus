# Nexus — brief de reprise

Nexus est un mod de stockage et d'automatisation **natif Horizon** (Rust), inspiré d'Applied Energistics 2 mais **pas un portage** : sa logique vient du vrai matériel informatique (câbles, switchs, disques, serveurs), simplifiée pour qu'un débutant s'y retrouve. Objectif : devenir le mod de stockage de référence des modpacks Horizon.

Documents de référence (dans ce dépôt) :

- `docs/dev.md` — installation, compilation, tests et état du code.

- `docs/spec.md` — les règles du jeu, système par système, avec les valeurs de départ. **C'est la référence pour coder.**
- `docs/conception.md` — architecture multithread, configuration, API, feuille de route, vérifications faites dans le code d'Horizon.

Version de travail partagée (commentable) : le doc « Nexus — conception d'un mod de stockage natif Horizon » sur claude.ai. Les fichiers ci-dessus en sont un instantané du 1er décembre 2026 ; si la spec change là-bas, réexporter.

## Trois règles qui priment sur tout

1. **Inspiré du réel, jamais compliqué** : on garde l'image et la logique (un disque stocke, un processeur calcule) sans faire monter un PC ni installer de système.
2. **Des objets ciblés** : chaque objet a un rôle clair ; les serveurs arrivent pré-assemblés et fonctionnent dès qu'on les glisse dans la baie.
3. **Jamais frustrant** : pas de latence, jamais de perte ni de destruction d'objets. Une contrainte (bande passante, distance, chaleur, énergie) ralentit ou met en pause, elle ne punit pas.

## Décisions tranchées (ne pas rouvrir sans l'auteur)

| Sujet | Décision |
| --- | --- |
| Nom | Nexus (vérifier qu'il est libre dans le registre Horizon) |
| Rapport à AE2 | Nouveau mod inspiré d'AE2 ; **pas de mode « canaux façon AE2 »** |
| Réseau | Bande passante par câble au lieu de canaux. Cuivre 10 Mo/s → 100 Mo/s → 1 Go/s avec longueur max comptée depuis le switch ; fibre sans limite de longueur. Chaque machine prend une bande passante fixe quand elle travaille ; un câble surchargé les ralentit toutes au prorata |
| Switch | Entrée en fibre ou en cuivre (on peut chaîner) ; sortie en **faisceau** posé en ligne sans ramification : chaque appareil collé prend un brin et le faisceau s'amincit après lui ; chaque brin est un lien dédié (seuls le switch et son câble d'entrée se partagent) ; 64 blocs max |
| Fibre | Seuls les switchs et les baies s'y branchent ; les autres appareils passent par un switch ou du cuivre |
| Lecteur de bureau | Disquettes et CD ; disques durs et SSD seulement dans un serveur de stockage |
| Latence | Aucune, nulle part |
| Perte d'objets | Jamais de destruction ni de volatilité |
| Stockage | Supports disquette → CD → disque dur → SSD (3 niveaux chacun, améliorables en gardant le contenu) ; d'autres technos plus tard |
| Serveurs | Pré-assemblés : stockage (slots supports), calcul (processeurs + RAM), réseau (longue distance + partage) |
| Autocraft | Cœurs = lots en parallèle, RAM = taille des commandes ; automates pour les machines d'autres mods ; **crafts à probabilité** (essais prévus = N ÷ p, essais max réglable) |
| Planificateur | Un bloc dédié avec des règles « quand … alors … », en plus des commandes automatiques des ports |
| Énergie | L'énergie commune d'Horizon (capacité `ENERGY`, équivalent FE), qui entre par une baie, un onduleur, un switch, un PC ou un lecteur de bureau ; **onduleur** en bloc sur le réseau ou en module de baie ; panne = pause par priorité, rien perdu |
| Chaleur | Quasi nulle au début, contrainte légère en fin de partie ; ralentit puis pause ; refroidissement par un seul bloc **échangeur** à modules (ventilateur, radiateur, ventirad, pompe, watercooling). Pas de salle à construire |
| Terminaux | PC de bureau ; smartphone comme terminal sans fil via bornes Wi-Fi (pas d'ordinateur portable, pas d'atténuation par les murs) |
| Distance | Fibre dans une dimension ; antenne satellite entre dimensions |
| Multijoueur | Partage entre amis via le serveur réseau : objets, machines, puissance de calcul ; coupure à tout moment |
| Unités affichées | Mo/Go/To, Mo/s / Go/s pour la bande passante, objets/s pour la vitesse, FE, °C |
| Unité commune | 1 objet = 1 Mo de stockage et de RAM ; multiples binaires (1 Go = 1 024 Mo). La bande passante est à part : la vitesse en objets/s est celle de la machine |
| Identifiant de réseau | Porté par les baies et les PC ; un réseau sans baie ni PC n'en a pas et le reprend à la reconnexion |
| Longueur du cuivre | Plus court chemin depuis l'origine la plus proche : switch, baie, PC ou lecteur de bureau |
| Usure des supports | Possible, désactivée par défaut |

## Écarté volontairement (ne pas reproposer)

- **Copier AE2** : canaux, contrôleur multibloc, cellules avec surcoût par type, cartes d'amélioration, overflow destruction, P2P/quantum bridge, sous-réseaux bricolés, level emitter + redstone, spatial IO, météorites/certus/presses, armes. Voir la section 14 de `docs/spec.md`.
- **Thème « Lumière »** (couleurs du spectre, relais laser, photolithe) : rejeté par l'auteur.
- **Réalisme pénible** : latence, RAM volatile, onduleur obligatoire contre les coupures, système d'exploitation à installer, cartes mères et alimentations à assembler, archivage programmé, atténuation Wi-Fi, ordinateur portable.

## Bestiaire (noms provisoires)

| Objet | Rôle | Équivalent AE2 |
| --- | --- | --- |
| Baie | Accueille les serveurs, alimente, refroidit | Contrôleur |
| Serveur de stockage | Contient les supports | ME Drive |
| Serveur de calcul | Exécute les commandes de craft | CPU de craft |
| Serveur réseau | Partage entre amis, liaisons longues | Quantum bridge, sous-réseaux |
| Disquette, CD, disque dur, SSD | Stocker les objets | Cellules |
| Lecteur de bureau | 2 supports, sans baie (début de partie) | ME Chest |
| Processeur | Crafts en parallèle | Co-processeurs |
| Barrette de RAM | Taille des commandes | Crafting storage |
| Câble cuivre (3 niveaux) | Relier les machines | Câbles |
| Fibre | Artère principale, longue distance | Câble dense, P2P |
| Switch | Passer au cuivre, faisceau | (nouveau) |
| Onduleur | Stocker l'énergie | Energy cell |
| Échangeur + modules | Refroidir la baie | (nouveau) |
| PC de bureau | Terminal (stock, craft, programmes, état) | Terminaux |
| Smartphone | Terminal sans fil | Terminal sans fil |
| Borne Wi-Fi | Couverture sans fil | Wireless access point |
| Antenne satellite | Relier deux dimensions | Quantum bridge |
| Port d'entrée / de sortie | Faire entrer / sortir des objets | Import / export bus |
| Partage réseau | Brancher un coffre comme un disque | Storage bus |
| Automate | Piloter les machines, crafts à probabilité | Pattern provider |
| Fabricateur | Exécuter les crafts | Molecular assembler |
| Programme (clé USB) | Recette encodée | Pattern |
| Testeur réseau | Bande passante utilisée et charge max théorique | Network tool |
| Planificateur | Règles « quand … alors … » | Level emitter + crafting card |

## Progression

| Étape | Stockage | Câbles | Calcul | Chaleur |
| --- | --- | --- | --- | --- |
| 1. Bureau | Disquettes dans un lecteur de bureau | Cuivre 10 Mo/s | Pas d'autocraft | Négligeable |
| 2. Première baie | CD, serveur de stockage | Cuivre 100 Mo/s, premier switch, première fibre | Serveur de calcul, 2 cœurs | Légère |
| 3. Automatisation | Disques durs | Cuivre 1 Go/s | 4 à 8 cœurs, automates | Échangeur + ventilateurs |
| 4. Grande base | SSD | Fibre rapide, Wi-Fi, smartphone | Plusieurs serveurs de calcul | Radiateurs, ventirads |
| 5. Fin de partie | Technos futures | Antenne satellite | Très nombreux cœurs | Watercooling |

## État au 2 décembre 2026

Le jalon 0 fonctionne en jeu. Le moteur (`src/engine/`, 41 tests) est branché sur Horizon :
- câbles cuivre 1 à 3 ;
- lecteur de bureau ;
- disquettes qui gardent leur contenu ;
- énergie `ENERGY` ;
- sauvegarde ;
- commandes `/nexus`.

Le benchmark de la porte du jalon 0 passe (1 M types, 10 000 machines : pire tick 1,3 ms pour 2 ms de budget), avec topologie et partage sur des workers, et les câbles hors de portée ont leur voyant rouge : **le jalon 0 est fermé** (2 décembre 2026). Voir `docs/dev.md` pour compiler, tester et lancer le benchmark.

**Le jalon 1 est fermé** le même jour (81 tests du moteur). Il apporte :
- le PC de bureau et son terminal ;
- CD et disques durs ;
- baies et serveurs de stockage ;
- ports d'entrée et de sortie ;
- switch, faisceau et fibre ;
- l'équilibrage réglable par fichier et data pack ;
- les recettes de tous les objets, avec les kits d'amélioration des supports.

On peut jouer en survie. La porte passe : avec 4 000 types, l'écran du PC reste à 120 images/s. Le détail des étapes est dans `docs/dev.md`.

**Le jalon 2 est fermé** le même jour. Il apporte l'autocraft complet :
- programmes sur clés USB, écrits au PC : recettes d'établi et traitements avec chance ;
- serveur de calcul (processeurs et RAM), fabricateurs et automates ;
- crafts à probabilité ;
- onglets Craft et État du PC (plan, lancement, suivi, annulation) ;
- planificateur à règles ;
- port de sortie qui commande ce qui manque.

La porte passe : zéro duplication ni perte d'objet sur 76 scénarios de fuzzing. Les 500 commandes du benchmark tiennent sous 0,5 ms par tick.

**Le contenu du jalon 3 est fait** (3 décembre 2026) :
- SSD ;
- onduleurs, en bloc et en module de baie ;
- chaleur des baies et échangeur à modules ;
- smartphone et bornes Wi-Fi ;
- partage entre amis par serveur réseau (objets, machines, cœurs ; commandes `/nexus share`).

Sa porte est franchie avec un mod compagnon de test (`src/testkit/`). Il joue l'autre mod dans trois scénarios : une machine servie par un automate, de l'énergie venue d'un autre mod, un addon par `nexus-api`. **Le jalon 3 est fermé.**

**Jalon 4** (3 décembre 2026) :
- fait :
  - guide pour les modpacks ;
  - `nexus-api` 1.0 (capacité `nexus:network`, éprouvée depuis un mod compilé à part) ;
  - antenne satellite (stock vu et pris entre dimensions, smartphone compris, chunks gardés chargés) ;
- fait aussi, ce qui restait des jalons précédents :
  - planificateur : énergie, chaleur, ports pilotés ;
  - chargeur de smartphone ;
  - consommation des serveurs ;
  - essais max par programme ;
  - propriété des réseaux pour le partage ;
  - chaleur dans l'onglet État ;
  - textures générées pour tout le mod ;
  - une face par ingrédient pour l'automate ;
  - le port de sortie par mod ou par tag ;
  - les ports sur les objets partagés ;
  - l'onglet « Partage entre amis » du terminal ;
  - l'autocraft entre dimensions (ingrédients de l'autre côté, pris au lancement) ;
  - les tutoriels 3D (maintenir W sur un objet dans l'inventaire) ;
- reste : la publication au registre, qui attend l'accord de l'auteur (nom et licence).

Encore à faire, hors spec stricte :
- les machines et les cœurs de l'autre dimension pour l'autocraft ;
- le prêt de machines dans l'onglet « Partage entre amis » (aujourd'hui `/nexus share machine`).

## Jalon 0 (cahier des charges d'origine)

Créer le projet (`cargo horizon-mod new nexus --template native`, Rust ≥ 1.95) et coder la plus petite tranche jouable :

- câble cuivre niveau 1 (10 Mo/s, 16 blocs) et formation du réseau ;
- lecteur de bureau avec 2 emplacements, disquettes 3 niveaux ;
- partage de la bande passante sur un worker, file de transactions appliquée au tick ;
- énergie via la capacité `ENERGY`, branchée directement sur le lecteur de bureau ;
- persistance des supports (Attachments) ;
- commandes `/nexus` de debug (lister le stock, insérer, extraire, afficher la vitesse et la bande passante).

Pas d'écran au jalon 0 : le PC arrive au jalon 1. Tests de non-régression dès le départ (aucune duplication ni perte d'objet, y compris en coupant un câble pendant un transfert).
