# Spécification des mécaniques de Nexus

Cette spec décrit chaque règle de Nexus telle qu'elle sera codée : comportements, formules, états et cas limites. Elle suit les décisions de `NEXUS_BRIEF.md` ; les valeurs chiffrées sont regroupées en section 13 et seront ajustées après des tests de jeu.

**Conventions**

- Trois principes s'appliquent partout : pas de latence, jamais de perte ni de destruction d'objets, une contrainte ralentit ou met en pause mais ne punit pas.
- Toute valeur numérique est une clé de config ; la valeur indiquée est le défaut.
- « Tick » = tick serveur (20 par seconde). Les quantités sont des entiers non signés de 128 bits.
- **1 objet = 1 Mo de stockage** : il occupe 1 Mo sur un support et 1 Mo de RAM pendant une commande. Les multiples sont binaires : 1 Go = 1 024 Mo, 1 To = 1 024 Go.
- **La bande passante est une grandeur à part.** Un câble en offre (en Mo/s), une machine en prend une part fixe quand elle travaille, et la vitesse en objets par seconde est celle de la machine (1.4). Un objet ne pèse rien sur un câble.
- Unités affichées : Mo, Go et To pour la capacité et la RAM, Mo/s et Go/s pour la bande passante, objets/s pour la vitesse des machines, FE pour l'énergie, °C pour la chaleur.

**Glossaire**

| Terme | Sens |
| --- | --- |
| Réseau | Ensemble connexe de câbles, switchs et appareils |
| Appareil | Tout bloc relié au réseau (lecteur, serveur, port, PC…) |
| Machine | Un appareil qui déplace des objets (lecteur de bureau, PC, port, fabricateur) : il a sa vitesse et prend de la bande passante quand il travaille |
| Lien | Un câble ou une fibre entre deux points, avec une bande passante max |
| Support | Disquette, CD, disque dur ou SSD : contient des objets |
| Programme | Recette encodée sur une clé USB |
| Commande | Une demande de fabrication, planifiée puis exécutée par un serveur de calcul |
| Instantané | Copie figée de l'état du réseau, publiée à chaque tick (voir `conception.md`) |

## 1. Réseau

Le réseau transporte des objets entre appareils ; sa seule limite est la bande passante des liens et la longueur du cuivre, jamais un nombre de canaux.

**1.1 Formation**

- Deux éléments adjacents (câble, switch, appareil) se connectent automatiquement, sauf la fibre et le faisceau qui ont leurs règles (1.2 et 1.3). Un ensemble connexe forme un réseau.
- Couper un câble scinde le réseau ; chaque morceau garde les supports qu'il contient. Rien n'est perdu, les commandes en cours qui ne trouvent plus leurs ressources passent en « bloqué ».
- **Identifiant** : il est porté par les points d'ancrage du réseau, c'est-à-dire ses baies et ses PC de bureau. Un réseau sans baie ni PC n'a pas d'identifiant ; il en reprend un dès qu'il est reconnecté à un ancrage.
- Ordre de priorité des ancrages : une baie passe avant un PC ; à égalité, le plus ancien l'emporte.
- **Scission** : le morceau qui contient l'ancrage prioritaire garde l'identifiant. Les autres morceaux qui ont un ancrage en reçoivent un nouveau ; ceux qui n'en ont pas restent sans identifiant.
- **Fusion** : le réseau fusionné prend l'identifiant de l'ancrage prioritaire, et tous ses ancrages l'adoptent.

**1.2 Câbles et fibre**

- Câble cuivre en trois niveaux de bande passante (10 Mo/s, 100 Mo/s, 1 Go/s) ; fibre en deux niveaux (10 Go/s, 100 Go/s). Valeurs en section 13.
- Le cuivre a une **longueur max**, comptée en blocs de câble par le plus court chemin depuis l'origine la plus proche. Une origine est un switch, une baie, un PC de bureau ou un lecteur de bureau. Au-delà, le câble ne transmet plus et affiche un voyant rouge ; rien ne se casse.
- Le voyant rouge s'allume sur les câbles au-delà de leur longueur max, et sur ceux qui ne sont reliés au réseau que par eux. Un câble qui ne touche aucune origine, même de loin, reste normal : il ne dépasse rien, il n'est relié à rien. Le voyant s'éteint dès que le câble repasse à portée (une origine plus proche, un câble de niveau supérieur).
- Seuls les blocs de câble comptent dans la longueur. Un appareil qui n'est pas une origine (un port, par exemple) relie les câbles qui le touchent, mais ne relance pas le compte.
- La fibre n'a pas de longueur max. Elle relie switchs, baies et sites distants. Seuls les switchs, les baies et l'antenne satellite s'y branchent : un PC, un port ou un lecteur posé contre une fibre ne s'y connecte pas, il passe par un switch ou par du cuivre. La fibre et le cuivre ne se branchent pas l'un sur l'autre : un switch fait le lien. La fibre est l'artère, le cuivre et le faisceau la distribution.
- Un câble ne compte pas des objets : il offre une bande passante que se partagent les machines qui travaillent à travers lui (1.4).

**1.3 Switch et faisceau**

- Un switch accepte en entrée une fibre ou un câble cuivre ; on peut donc chaîner des switchs.
- En sortie, on tire un **faisceau** depuis le switch : on le pose comme un câble, en une seule ligne, sans ramification. Il contient autant de brins que le switch a de ports (8, 24 ou 48).
- **Pose** : un bloc de faisceau se pose seulement contre un switch, ou contre le dernier bloc d'un faisceau ; ailleurs, ou contre un bloc qui a déjà une suite, la pose est refusée. Chaque bloc retient le côté d'où il vient : deux faisceaux posés côte à côte ne se mélangent pas. Une ramification faite autrement (par commande) ne transmet pas : le premier bloc dans l'ordre des côtés (bas, haut, nord, sud, ouest, est) continue la ligne, l'autre reste en rouge avec sa suite.
- Chaque appareil collé au faisceau prend un brin, et le faisceau s'amincit après lui (quatre épaisseurs, selon les brins encore libres). Les brins se donnent dans l'ordre de la ligne, du switch vers le bout ; un appareil collé à deux blocs n'en prend qu'un. Quand tous les brins sont pris, un nouvel appareil collé au faisceau ne s'y connecte pas. Un switch collé au faisceau n'en prend pas : il entre par la fibre ou le cuivre.
- Un switch peut tirer plusieurs faisceaux, par ses différentes faces : ils se partagent ses ports, dans l'ordre des faces.
- Chaque brin est un lien dédié : les appareils d'un même faisceau ne se partagent pas sa bande passante, seulement celle du switch et de son câble d'entrée.
- Un faisceau mesure au plus 64 blocs, comptés depuis le switch ; au-delà, il est en rouge et ne transmet pas. Un câble cuivre ou une fibre ne se branche pas sur un faisceau.
- Le switch a une bande passante interne max (section 13) : la somme de ce que prennent les machines qui passent par lui ne peut pas la dépasser.

**1.4 Bande passante**

- Un câble offre une bande passante, en Mo/s. Une **machine** (lecteur de bureau, PC, port, fabricateur) en prend une part fixe quand elle travaille, sur chaque câble entre elle et le support qu'elle lit ou écrit. Valeurs en section 13.
- La vitesse en objets par seconde est celle de la machine, quel que soit l'objet. La bande passante ne l'augmente jamais : elle la freine seulement quand un câble est saturé.
- Une machine sans travail ne prend rien. On peut donc brancher plus de machines qu'un câble n'en fait tourner à la fois ; le testeur réseau montre la charge max théorique (1.5).
- Quand les machines qui travaillent demandent plus que ce qu'offre un câble, il est partagé équitablement (partage max-min) et chacune ralentit au prorata : une machine qui reçoit la moitié de sa bande passante tourne à mi-vitesse. Rien ne s'arrête et aucun transfert n'est annulé.
- Un transfert qui ne traverse aucun câble (dans un même appareil, ou entre deux appareils collés) obtient toute sa bande passante : seule la vitesse de la machine compte.
- **Le trafic suit l'arbre du réseau.** L'arbre part du plus ancien appareil du réseau et suit un parcours en largeur, dans un ordre fixe. Entre deux appareils, le trafic prend le chemin qui les relie dans cet arbre. Dans un réseau sans boucle, c'est le plus court chemin. Dans une boucle, un câble en double ne porte pas de trafic : doubler un câble ne double pas la bande passante, il faut un câble de niveau supérieur.
- Le partage se recalcule sur un worker quand quelque chose change : topologie, machine qui commence ou s'arrête, changement de support. D'ici là, chaque machine garde sa part ; une machine qui démarre attend la sienne quelques ticks au plus.
- **Tout se compte en entiers, sans arrondi.** La bande passante se partage au Ko/s près (1 Mo/s = 1 024 Ko/s), pour que beaucoup de machines sur un petit câble reçoivent chacune une part égale. À chaque tick, une machine gagne `bande passante obtenue × vitesse` crédits, et un objet coûte `20 × bande passante demandée`. À pleine bande passante, elle déplace donc exactement sa vitesse ; le reste passe au tick suivant. Un lecteur de bureau (10 objets/s) envoie ainsi un objet tous les 2 ticks.

**1.5 Testeur réseau**

- Clic sur un câble, un switch ou un appareil : bande passante utilisée, bande passante du lien, longueur de cuivre utilisée sur la longueur max.
- **Charge max théorique** : la somme des bandes passantes de toutes les machines qui passent par ce lien, comme si elles travaillaient en même temps, comparée à celle du lien. Affichée en pourcentage, en orange au-delà de 80 %, en rouge au-delà de 100 %. Au-delà de 100 %, les machines ralentissent quand elles travaillent toutes ensemble.

## 2. Énergie

Nexus n'a pas d'unité à lui : il consomme l'énergie commune aux mods d'Horizon (capacité `ENERGY`, équivalent FE), et un onduleur la stocke.

- **Entrée** : n'importe quel câble d'énergie d'un autre mod branché sur une baie, un onduleur, un switch, un PC de bureau ou un lecteur de bureau alimente tout le réseau. On peut ainsi démarrer avec un seul lecteur de bureau, sans baie.
- **Tampon** : chaque appareil qui reçoit l'énergie garde un petit tampon (section 13). Les tampons d'un réseau s'additionnent à ses onduleurs pour former sa réserve.
- **Onduleur** : existe en bloc posé n'importe où sur le réseau, et en module qui occupe un emplacement de baie. Les capacités s'additionnent en une seule réserve par réseau.
- **Onduleur créatif** : un bloc du mode créatif, sans recette, pour les tests. Branché sur un réseau, il remet chaque tick sa réserve à plein (un milliard de FE) : le réseau ne manque jamais d'énergie. Il ne consomme rien et n'allonge pas la portée du cuivre. Cassé, il emporte sa réserve.
- **Consommation** : chaque appareil a une consommation de veille et une consommation en activité (section 13). Un câble ne consomme rien.
- **Manque d'énergie** : quand la réserve est vide, les appareils se mettent en pause dans cet ordre : ports d'entrée et de sortie, fabricateurs et automates, serveurs de calcul, puis le reste. Le stockage reste toujours lisible depuis le PC. Rien n'est perdu ; tout reprend quand l'énergie revient.
- Le PC affiche l'énergie entrante, consommée et en réserve, avec une estimation du temps restant.

## 3. Chaleur

La chaleur est quasi absente en début de partie et devient une petite contrainte avec le matériel haut de gamme ; elle ralentit puis met en pause, sans aucun dégât.

**3.1 Modèle**

- La chaleur se calcule **par baie**. Chaque composant actif produit une quantité de chaleur fixe par tick (section 13) ; un composant inactif ne chauffe pas.
- La baie dissipe une quantité de base à l'air libre, plus ce qu'apportent les modules de son échangeur.
- Température = 20 °C + (chaleur produite − dissipation) × facteur, jamais en dessous de 20 °C. Elle monte et descend progressivement (lissage sur quelques secondes) pour éviter les à-coups.
- Les appareils hors baie (lecteur de bureau, ports, PC) ne chauffent pas.

**3.2 Effets**

| Température | Effet |
| --- | --- |
| Sous 70 °C | Normal |
| 70 à 90 °C | Vitesse des serveurs réduite progressivement, jusqu'à 50 % à 90 °C |
| 90 °C et plus | Les serveurs de la baie se mettent en pause |
| Retour sous 80 °C | Reprise (écart de 10 °C pour éviter les clignotements) |

**3.3 Échangeur**

- Un bloc collé à la baie, avec 4 emplacements de modules : ventilateur, radiateur, ventirad, pompe, watercooling.
- Le watercooling n'agit que si une pompe est aussi installée. Les modules consomment un peu d'énergie.
- Pas de bâtiment, pas d'orientation, pas de salle : tout se joue dans l'échangeur.

**3.4 Précisions (codé au jalon 3)**

- Un support est actif s'il a été lu ou écrit par un transfert pendant la dernière seconde.
- Un processeur chauffe au prorata de ses cœurs actifs : ceux dont le lot avance, ou qui en ont envoyé un dans la dernière seconde. Un lot qui attend sa baie ou sa machine ne chauffe pas.
- La température suit sa cible d'un quart de l'écart par seconde.
- Le ralentissement espace les lots des cœurs de la baie et réduit le débit de ses supports. En pause, la baie compte comme sans énergie : ses supports et ses cœurs attendent, et ses commandes affichent « baie en surchauffe ».
- Un échangeur refroidit la première baie qu'il touche ; une baie peut avoir plusieurs échangeurs. Sans énergie, ses modules s'arrêtent.
- Son écran affiche la température de la baie, ce qu'elle produit et dissipe, et son état.
- Réglages (`balance.toml`, en dixièmes de °C) :
  - `heat.enabled`, `heat.multiplier` ;
  - `heat.media.<famille>`, `heat.air` ;
  - `processor.<nom>.heat` ;
  - `exchanger.<module>.cooling` et `.power`, où le module vaut `fan`, `radiator`, `cpu_cooler`, `pump` ou `watercooling`.

## 4. Types de ressources

Tout ce que le réseau manipule passe par un registre de types : objets et fluides au départ, d'autres types ajoutés par des addons.

| Champ | Objets | Fluides |
| --- | --- | --- |
| `id` | `nexus:item` | `nexus:fluid` |
| Unité affichée | objet | seau |
| Place sur un support | 1 Mo par objet | 1 Mo par seau |
| RAM pendant une commande | 1 Mo par objet | 1 Mo par seau |
| Clé d'identité | objet + composants | fluide + composants |

- Les fluides sont comptés au millième de seau près, comme le reste de l'écosystème. Un seau entamé occupe 1 Mo entier.
- La bande passante ne dépend pas du type : objets et fluides passent à la vitesse de la machine qui les déplace.

- Toute fonction (support, port, programme, planificateur, terminal) est écrite contre l'interface de type, jamais contre « objet » ou « fluide » en dur.
- Un addon peut déclarer un type (énergie stockée, gaz, mana) avec ses unités ; supports, ports et terminal le gèrent sans code supplémentaire.

## 5. Stockage

Le stockage du réseau est la somme de tous les supports insérés (lecteurs, serveurs de stockage) et de tous les coffres partagés.

**5.1 Supports**

- Quatre familles : disquette, CD, disque dur, SSD ; chacune en trois niveaux (section 13). D'autres familles pourront s'ajouter en fin de partie.
- Un support a une **capacité** (en Mo, 1 Mo par objet) et un **nombre max de types** différents. Pas de surcoût par type : la capacité affichée est celle qu'on obtient.
- **Amélioration** : on fait passer un support au niveau supérieur de sa famille en le craftant avec un kit d'amélioration ; son contenu est conservé. Il y a deux kits, communs à toutes les familles : le kit niveau 2 (du niveau 1 au 2) et le kit niveau 3 (du 2 au 3). Un support de niveau 2 ou 3 n'a pas d'autre recette : un neuf se fait aussi à partir d'un support vide du niveau d'en dessous.
- Un support retiré garde son contenu (affiché dans l'infobulle) et peut être remis dans n'importe quel réseau.

**5.2 Où vont les objets**

1. Un objet entrant va d'abord vers le stockage de priorité la plus haute.
2. À priorité égale, vers un support qui contient déjà cet objet ; sinon vers le support le moins rempli, en proportion de sa capacité.
3. Un objet sortant est pris dans le stockage de priorité la plus basse.
4. À égalité complète, ordre déterministe (identifiant de l'appareil), pour que les tests soient reproductibles.
5. Un transfert garde le support choisi tant qu'il reste valable : de la place pour un objet entrant, l'objet pour un objet sortant, le même réseau, de l'énergie. Après un changement de supports, de priorité ou de réseau, il revoit son choix dans les ticks qui suivent.

- Un support peut être **réservé** à certains objets depuis le PC (liste blanche, par tag ou par mod).
- Quand tout est plein, l'objet n'entre pas : il reste dans sa source (coffre, machine). Il n'est jamais détruit.

**5.3 Partage réseau d'un coffre**

- Un bloc posé contre un coffre ou un inventaire d'un autre mod l'expose comme un support : en lecture seule, ou en lecture et écriture.
- Priorité et filtres comme un support. Les inventaires sont mis en cache et relus seulement quand ils changent.

## 6. Baie et serveurs

La baie est le cœur d'une installation ; les serveurs arrivent pré-assemblés et fonctionnent dès qu'on les y glisse.

- **Lecteur de bureau** : avant la baie, un petit bloc avec 2 emplacements de support, pour des disquettes ou des CD. Il suffit pour démarrer. Les disques durs et les SSD demandent un serveur de stockage.
- **Baie** : un bloc de 2 de haut avec 4 emplacements (baie simple) ou 8 (grande baie). Plusieurs baies sur un même réseau additionnent leurs serveurs. (Au jalon 1, la baie n'a qu'un bloc de haut ; la forme à deux étages viendra avec ses vrais modèles.)
- **Serveurs** : chacun occupe un emplacement.

| Serveur | Emplacements internes | Rôle |
| --- | --- | --- |
| Serveur de stockage | 4 supports (8 pour la version avancée) | Rend ses supports disponibles au réseau |
| Serveur de calcul | 2 processeurs, 4 barrettes de RAM | Planifie et exécute les commandes de craft |
| Serveur réseau | aucun | Liaisons longue distance et partage entre amis |
| Module onduleur | aucun | Stocke de l'énergie |

- **Écran de la baie** : une ligne par emplacement de serveur, avec les places de support du serveur posé. Un clic avec un serveur ou un support en main le pose à la place visée ; main vide, il sort dans la main avec tout son contenu. La case d'insertion, à droite de la barre d'outils, ne prend que des serveurs et des supports : ce qu'on y pose (à la main ou par maj + clic) va à la première place libre qui convient.
- Un serveur sorti de sa baie garde ses supports, à leur place, et chaque support son contenu.
- L'échangeur se colle à la baie (section 3). Une baie sans échangeur fonctionne normalement tant qu'elle ne chauffe pas.
- Casser une baie rend ses serveurs avec leur contenu intact.

## 7. Autocraft

Une commande transforme une demande (« 64 processeurs ») en plan, réserve les ingrédients dans un serveur de calcul, puis envoie des lots aux machines jusqu'au retour de tous les résultats.

**7.1 Programmes**

| Type | Contenu | Exécuté par |
| --- | --- | --- |
| Craft | Recette d'établi, tailleur de pierre, forge | Fabricateur |
| Traitement | Entrées et sorties libres, pour toute machine | Automate |
| Probabiliste | Traitement dont la sortie n'arrive qu'avec une probabilité p | Automate |
| Virtuel | Pas d'entrée : l'objet « finira par arriver » (ferme) | Planificateur ou automate |

- Les programmes s'écrivent sur le PC et se rangent sur une clé USB, insérée dans un automate ou un fabricateur.
- Substitutions par tag possibles sur les programmes de craft. Sous-produits déclarés et rangés dans le réseau.
- **Où tourne un programme** : un programme de craft, où que soit sa clé, tourne sur n'importe quel fabricateur du réseau. On range donc ses clés dans un fabricateur, et on en ajoute d'autres pour aller plus vite. Un programme de traitement tourne sur l'automate qui a sa clé : il est lié à sa machine.
- Une commande garde sa copie des programmes de son plan : retirer une clé ne l'arrête pas.

**7.2 Calcul du plan**

1. Prendre d'abord ce qui est en stock, puis choisir un programme pour le manque (priorité la plus haute d'abord, en sautant ceux dont les ingrédients manquent).
2. Descendre récursivement ; refuser les cycles sauf via un programme virtuel.
3. Regrouper les exécutions identiques en lots, calculer la RAM nécessaire.
4. Résultat : plan réalisable, ou liste des manques par objet. Le joueur voit le plan avant de confirmer.

- On ne prend pas l'objet demandé dans le stock : demander 64 coffres en fabrique 64.
- Le stock compté est celui des supports alimentés, comme pour une sortie (5.2). Ce que le plan produit en trop (sous-produits, exécutions arrondies) sert d'abord aux étapes suivantes.
- Un programme qui demande un objet déjà en cours de fabrication plus haut est écarté. Les manques affichés sont alors ceux d'avant la boucle.
- **RAM d'un plan** : chaque objet qui entre dans la commande, pris au stock ou fabriqué, compte 1 Mo. Le plan qui fait 2 coffres avec 2 bûches et 10 planches occupe 22 Mo (12 objets pris, 8 planches et 2 coffres fabriqués).

- Le calcul tourne sur un worker avec un temps max ; dépassement = échec affiché, jamais de gel du serveur.

**7.3 Crafts à probabilité**

- Pour obtenir N objets avec une probabilité p par essai, le plan prévoit **N ÷ p essais** (arrondi au supérieur) et réserve les ingrédients en conséquence. C'est un ordre de grandeur.
- L'automate relance tant que N n'est pas atteint. Les ingrédients réservés en trop reviennent au réseau à la fin.
- En cas de malchance, il continue au-delà de N ÷ p jusqu'à un **nombre d'essais max** (par défaut 3 × N ÷ p, réglable par programme). Au-delà, la commande passe en « bloqué : malchance » avec un bouton pour continuer.
- Les essais en plus prennent leurs ingrédients au stock du réseau au moment de partir. « Continuer » accorde autant d'essais que prévu au départ.
- Ce qu'un craft à probabilité donne en trop ne sert pas aux étapes suivantes du plan : rien ne le garantit. Il rejoint le stock à la fin.
- La chance se choisit en écrivant le programme : 100, 75, 50, 25, 10, 5 ou 1 %. Le nombre d'essais max aussi, d'un clic droit sur le même bouton : 3, 5, 10 ou 20 fois les essais prévus. La clé l'affiche dans son infobulle.

**7.4 Serveur de calcul**

- Chaque **cœur** de processeur mène un lot à la fois : 8 cœurs = 8 lots en parallèle, toutes commandes confondues.
- La **fréquence** fixe le nombre de lots qu'un cœur envoie par seconde.
- La **RAM** fixe la taille max d'une commande (objets en cours, intermédiaires compris). Plusieurs commandes se partagent la RAM d'un serveur.
- Plusieurs serveurs de calcul d'un réseau forment un seul ensemble : l'ordonnanceur répartit les lots entre tous les cœurs disponibles.
- Une commande vit dans un serveur de calcul : le premier du réseau qui a assez de RAM libre. Ses ingrédients y sont réservés au lancement.
- **Lot** : un lot vers un fabricateur compte autant d'exécutions que le fabricateur en fait en une seconde (1, 4 ou 16), moins s'il en reste moins ou si les ingrédients ne sont pas encore là. Un cœur mène un lot à la fois. Après un envoi, il attend aussi 1 ÷ fréquence seconde avant le suivant.
- Un fabricateur au travail prend sa bande passante entre lui et la baie de la commande, comme une machine (1.4).

**7.5 Fabricateur et automate**

- **Fabricateur** : exécute les programmes de craft reçus du réseau, sans machine externe. Vitesse selon son niveau.
- **Automate** : posé contre une machine d'un autre mod. Il envoie les ingrédients (face choisie par ingrédient), attend le résultat et le renvoie au réseau. Mode « attendre que la machine soit vide » pour les machines sensibles.
- Un lot part entier ou pas du tout ; un automate ne garde jamais d'ingrédients en stock.
- **Faces** : l'automate pousse les ingrédients par la face de la machine qui le touche, et reprend les résultats par toutes ses cases. Un ingrédient peut avoir sa propre face (codé au jalon 4) : en écrivant un programme « machine », maj + clic sur sa case choisit la face de la machine par où il entre (bas, haut, nord, sud, ouest, est), marquée d'une lettre. Un four reçoit ainsi son minerai par le dessus et son charbon par le côté.
- Un lot d'automate compte au plus 64 exécutions. Il est fini quand tous ses résultats sont repris ; pour un craft à probabilité, quand ses ingrédients sont consommés et que rien ne sort plus depuis 2 secondes.
- Un automate cassé laisse son lot dans la machine : on y reprend les ingrédients. La commande attend alors des intermédiaires qui ne viendront plus, et peut être annulée.

**7.6 Erreurs et annulation**

- Annuler une commande rend au réseau tout ce qu'elle réservait ; les lots en cours sont rangés à leur retour.
- Une commande sans progrès pendant 30 secondes passe en « bloqué » avec sa cause (machine pleine, énergie, chaleur, ingrédient disparu, malchance).
- Les commandes sont sauvegardées : un redémarrage du serveur reprend où elles en étaient.
- **Causes affichées** : pas de fabricateur, pas de processeur, sans énergie, stockage plein (ce qui doit rentrer attend dans la RAM, essai chaque seconde), en attente.
- Un serveur de calcul qui tient des commandes ne sort pas de sa baie, et une barrette dont la RAM sert reste en place : il faut d'abord annuler. Un processeur peut partir ; la commande attend.
- Un fabricateur cassé rend son lot à la commande : les ingrédients pas utilisés et ce qui est déjà fait. La commande le renvoie à un autre fabricateur.
- Une baie cassée annule ses commandes. Ce qu'elles gardaient retourne au réseau, et ce qui n'y trouve pas de place tombe au sol avec les serveurs.

## 8. Cycle de vie d'une commande

```mermaid
stateDiagram-v2
    [*] --> Demande
    Demande --> CalculDuPlan
    CalculDuPlan --> ManquesAffiches: non réalisable
    CalculDuPlan --> ReservationAtomique: réalisable
    ReservationAtomique --> CalculDuPlan: ingrédients disparus entre-temps
    ReservationAtomique --> EnCours: réservé
    EnCours --> Bloque: sans progrès (cause)
    Bloque --> EnCours: reprise
    EnCours --> Termine: tous les lots revenus
    Bloque --> Annule: annuler
    EnCours --> Annule: annuler
    Termine --> [*]
    Annule --> [*]
    ManquesAffiches --> [*]
```

Une commande peut être annulée à tout moment depuis « En cours » ou « Bloqué » ; tout ce que le serveur de calcul contient revient au réseau, et les lots déjà poussés sont rangés à leur retour.

## 9. Entrées, sorties et planificateur

**9.1 Ports**

- **Port d'entrée** : posé contre un inventaire, il en aspire les objets vers le réseau. **Port de sortie** : il pousse des objets choisis vers l'inventaire voisin.
- **Pose** : un port regarde le bloc contre lequel on l'a posé, par la face qui touche le port. Il se relie au réseau comme tout appareil (câble ou appareil voisin) ; ce n'est pas une origine du cuivre. Il n'a pas de tampon d'énergie : elle entre par les autres appareils.
- Trois niveaux de port (normal, rapide, très rapide) au lieu de cartes d'amélioration : seule la vitesse change, avec la bande passante qu'elle demande (section 13).
- **Filtres** : neuf cases dessinées dans l'écran du port (Horizon n'a pas d'emplacements fantômes). Un clic avec un objet en main le copie dans la case, l'objet reste en main ; un clic main vide vide la case.
  - Port d'entrée : liste noire par défaut (vide, il prend tout) ou liste blanche, par un bouton « Tout sauf » / « Seulement ». Un clic droit sur une case change sa façon de comparer : l'objet exact (composants compris), puis tout son mod, puis chacun de ses tags par ordre alphabétique, et de nouveau l'objet exact. Un repère « @ » ou « # » le montre dans la case.
  - Port de sortie : il pousse, à tour de rôle, les objets de ses cases ; sans case remplie, il ne fait rien. Un clic droit change aussi la façon de comparer de ses cases (codé au jalon 4) : une case « mod » ou « tag » pousse chaque objet du réseau qui en est. Sans parcourir le stock à chaque recherche : chaque seconde, le jeu vérifie seulement les types qu'il ne connaissait pas (au plus 4 096 par port), et le port ne regarde que les types qui répondent. Seules les cases exactes se commandent automatiquement.
- **Travail** : un port prend un type à la fois, en entier (tout ce que l'inventaire en a, ou tout ce que l'inventaire visé peut en recevoir), puis cherche le suivant. Un port d'entrée saute les cases d'où l'objet ne peut pas sortir (le combustible d'un four vu de côté, par exemple). Quand l'inventaire est vide ou plein, ou le réseau plein ou vide, le transfert s'arrête et le port attend.
- Option du port de sortie : **commander automatiquement** ce qui manque pour maintenir un niveau donné dans l'inventaire voisin. Le niveau est ce que l'inventaire peut recevoir : quand un objet de ses cases manque dans le réseau, le port en commande ce qui tient, une pile au plus, si le réseau sait le fabriquer et qu'aucune commande de cet objet ne tourne.
- Un port ne prend de la bande passante et ne consomme de l'énergie que quand il déplace quelque chose. Sans travail, il regarde son inventaire à chaque tick, puis tous les 2, 4, 8 et 16 ticks, et enfin une fois par seconde ; il reprend sa cadence dès qu'il trouve quelque chose.

**9.2 Planificateur**

- Un bloc dédié qui contient jusqu'à 16 règles « quand … alors … », écrites depuis le PC ou son propre écran.
- Déclencheurs : niveau d'un objet (au-dessus ou en dessous d'un seuil), intervalle de temps, signal redstone, état du réseau (énergie, chaleur).
- Actions : lancer une commande de N objets, activer ou couper un port, émettre un signal redstone.
- Seuils avec un écart haut et bas pour éviter qu'une règle se déclenche en boucle. Une règle ne relance pas une commande déjà en cours pour le même objet.
- **Écart** : 10 % du seuil, au moins 1. Une règle « sous 100 » se déclenche sous 100, puis ne se réarme qu'à 110 ; « au-dessus de 100 » se réarme à 90. Une règle « signal » tient son signal jusqu'à son réarmement.
- Un intervalle émet son signal pendant une seconde. Une règle redstone se déclenche au front montant et émet tant que le signal reçu dure.
- Le planificateur émet un signal de 15 par toutes ses faces, tant qu'une de ses règles « signal » est vraie.
- Énergie et chaleur (codé au jalon 4) : « E » se déclenche quand la réserve du réseau passe sous le seuil (en FE, réglé par milliers), « C » quand sa baie la plus chaude passe au-dessus du seuil (en °C).
- Ports (codé au jalon 4) : « P- » coupe les ports qui touchent le planificateur tant que la règle est vraie ; « P+ » ne les fait tourner que tant qu'elle l'est. Sans règle de port, le planificateur ne touche pas aux ports. Exemple : « C au-dessus de 60 °C → P- » sur le port qui remplit la baie la régule sans jamais la mettre en pause.
- Les règles sont évaluées sur l'instantané, une fois par seconde, sur un worker.

## 10. Terminaux

- **PC de bureau** : un seul bloc pour tout. Onglets : stock (recherche, tri, dépôt et retrait), craft (grille 3×3 qui se recharge depuis le réseau, demandes de fabrication), programmes (écriture sur clé USB), état (énergie, chaleur par baie, bande passante, commandes en cours).
- **Disposition de l'onglet stock** : réglable par chaque joueur (nombre de colonnes et de lignes de la grille, réglage gardé côté client) ; par défaut, celle d'un double coffre : une grille de 9 × 6 au-dessus de l'inventaire du joueur. La recherche et les boutons de tri sont au-dessus de la grille, la barre de défilement à sa droite.
- **Clics dans la grille** : avec une pile en main, n'importe quel clic la range dans le réseau. Main vide, un clic gauche prend une pile du type visé, un clic droit une demi-pile, maj + clic une pile vers l'inventaire.
- **Case de dépôt**, à droite de la barre d'outils : ce qu'on y pose (à la main, ou par maj + clic depuis l'inventaire) entre dans le réseau ; ce qui ne rentre pas y reste, visible et reprenable.
- **Cadence** : retraits et dépôts sont immédiats, sans latence, mais suivent la vitesse du PC (section 13) : une pile d'avance, puis 64 objets par seconde. Sans énergie, le terminal ne déplace rien ; le stock reste lisible.
- **Tri** : par quantité (par défaut), par nom ou par mod, d'un bouton à gauche de la recherche.
- **Recherche** : texte libre tolérant aux fautes, `#` pour un tag, `@` pour un mod ; tri par nom, quantité ou mod ; filtre « en stock » ou « fabricable ». Le tri et la recherche tournent côté client, sur ses propres threads.
- **Smartphone** : les mêmes onglets, sur soi. Fonctionne à portée d'une borne Wi-Fi du réseau. Batterie rechargeable sur le PC ou un chargeur.
- **Borne Wi-Fi** : portée en blocs autour d'elle (section 13), trois niveaux. Plusieurs bornes étendent la couverture. Pas d'atténuation par les murs.
- Le smartphone est lié à un réseau en le posant sur le PC de ce réseau.
- Précisions (codé au jalon 3) :
  - On le lie d'un clic droit sur un PC du réseau, ce qui recharge aussi sa batterie.
  - Un clic droit en l'air ouvre son terminal, s'il reste de la batterie et qu'une borne alimentée du réseau couvre le joueur. Il travaille par la borne la plus proche, à la cadence d'un PC ; une autre borne prend le relais quand on se déplace.
  - Hors de portée, objet rangé ou batterie vide : le terminal se ferme, avec un message.
  - Son menu n'a pas de bloc, donc la souris n'y porte pas de pile. Ce qu'on prend dans le stock va droit dans l'inventaire. Un clic sur une pile de l'inventaire la range dans le réseau.
  - La recharge se paie : sur le PC, la batterie prend ce qui lui manque sur la réserve du réseau ; un **chargeur** (un bloc à une case, sur le réseau) recharge le smartphone qu'on y pose, jusqu'à 10 000 FE par seconde.
  - Dans une autre dimension, le smartphone passe par une borne d'un réseau relié au sien par satellite : son terminal y voit et prend le stock de son réseau par la liaison.

**Tutoriels 3D** (codé au jalon 4)

- Dans un inventaire, maintenir **W** sur un objet de Nexus pendant moins d'une seconde ouvre son tutoriel ; son infobulle le rappelle. Une jauge suit la souris pendant qu'on maintient la touche.
- Le tutoriel est un écran du mod au-dessus du monde : une petite construction sur un sol en damier se monte étape par étape. Les blocs tombent en place, une bulle de texte accrochée à un bloc explique l'étape, des contours colorés désignent des blocs, des objets circulent le long des câbles.
- On le tourne en glissant la souris, on zoome à la molette. En bas : la frise des étapes, et les boutons scène précédente, étape précédente, pause (ou rejouer à la fin), étape suivante, scène suivante, et « Fermer ». Les flèches changent d'étape, Espace met en pause, Échap ferme. Ouvert depuis l'inventaire du joueur, on y revient en fermant.
- Neuf tutoriels, de une ou deux scènes : le réseau (et la portée du cuivre), switch, fibre et faisceau, les ports, la baie (et la chaleur), l'autocraft, l'automate, le planificateur, Wi-Fi et smartphone, longue distance et partage. Chaque objet de Nexus ouvre celui de son sujet.
- Les textes sont traduits (français, anglais) ; ils reprennent les règles de cette spec.

## 11. Longue distance et partage entre amis

**11.1 Longue distance**

- Dans une même dimension : la fibre, sans limite de longueur. Les deux bouts doivent être chargés ; le serveur réseau garde chargés les chunks de ses liaisons.
- Entre dimensions : une **antenne satellite** de chaque côté, reliée à un serveur réseau. Les deux antennes forment une liaison à la bande passante de la meilleure fibre. Elle consomme beaucoup d'énergie (section 13).
- Précisions (codé au jalon 4) :
  - La liaison se crée comme un partage : `/nexus share invite` d'un côté, `/nexus share join` depuis l'autre dimension. Il faut une antenne alimentée et un serveur réseau des deux côtés.
  - Chaque terminal (PC, smartphone) voit tout le stock propre de l'autre côté, recopié chaque seconde, et y prend ce qui manque chez lui. La prise se fait sur les deux dimensions à la fois : rien n'est pris deux fois.
  - Les antennes consomment 128 FE par tick tant que la liaison vaut ; sans liaison, rien.
  - Tant que la liaison vaut, chaque antenne garde son chunk chargé (un ticket de chunk de Nexus) : l'autre dimension tourne sans joueur. La coupure rend les tickets.
  - Autocraft : un plan demandé au terminal compte aussi les ingrédients vus de l'autre côté. Au lancement, ce qui manque chez soi (et chez les amis) se prend de l'autre côté, dans la même opération que le reste : si la vue est en retard sur l'autre côté, rien ne bouge et le plan se recalcule. Les ingrédients rejoignent la RAM de la commande ; la fabrication se fait chez soi.
  - Les commandes lancées sans terminal (port de sortie, planificateur, `nexus-api`) ne comptent que leur dimension : elles se lancent dans le moteur, qui ne tient qu'un niveau.
  - Pas encore codé : les machines et les cœurs de l'autre dimension.

**11.2 Partage entre amis**

- Deux réseaux de joueurs différents se relient par un **serveur réseau** de chaque côté (par fibre ou satellite). Chacun garde son propre réseau.
- Chaque joueur choisit ce qu'il partage :
  - des **objets** : une liste, en lecture seule ou en lecture et écriture, avec un plafond optionnel ;
  - des **machines** : certains automates et fabricateurs utilisables par les commandes de l'ami ;
  - de la **puissance de calcul** : un nombre de cœurs prêtés à ses commandes.
- Le partage se coupe à tout moment. Les commandes de l'ami en cours finissent ce qu'elles ont commencé, puis s'arrêtent ; rien ne se perd.
- Un journal liste ce que chacun a pris ou fabriqué chez l'autre.

**11.3 Précisions (codé au jalon 3)**

- Le serveur réseau est un serveur de baie sans support. Un lien vaut tant que les deux réseaux en ont un dans une baie alimentée.
- **Invitation** : `/nexus share invite <appareil>` donne un code valable 5 minutes ; l'ami tape `/nexus share join <appareil de son réseau> <code>`.
- **Objets** : `/nexus share item <appareil> <objet> <écriture> [plafond]`, et `unitem` pour retirer.
  - En lecture seule, l'ami voit l'objet dans son terminal et le prend ; ses commandes de craft s'en servent.
  - En écriture, son réseau y range aussi ce qu'il n'a plus la place de garder.
  - Le plafond borne ce que l'ami voit à la fois, et ce qu'il range.
- **Machines** : `/nexus share machine` sur un fabricateur ou un automate le prête, ou le reprend. Les commandes de l'ami y envoient leurs lots, et les programmes de ses clés comptent pour leurs plans.
- **Cœurs** : `/nexus share cores <appareil> <nombre>` prête les premiers cœurs des serveurs de calcul.
- **Ports** (codé au jalon 4) : un port de sortie de l'ami sort aussi ce qu'on lui partage, quand son réseau n'en a pas ; son port d'entrée range chez nous ce qu'on ouvre en écriture, quand son réseau est plein, sous le plafond. Le journal le note.
- **Propriété** : le premier joueur qui règle le partage d'un réseau en devient le propriétaire ; ensuite, lui seul (ou un opérateur) en règle le partage. `list` le nomme ; lire ne demande rien.
- **Écran** (codé au jalon 4) : l'onglet « Partage entre amis » du terminal (PC et smartphone) fait la même chose que les commandes, sauf le prêt de machines.
  - En haut : le propriétaire ; « Inviter » affiche le code ; « Rejoindre » prend le code tapé dans le champ de recherche ; « Couper ». Le message de la dernière action suit, entier au survol.
  - Les cœurs prêtés, avec « − » et « + ».
  - Les objets partagés, sur une ligne. Un clic sur « + » partage, en lecture seule, l'objet porté par la souris (avec le smartphone : celui de l'autre main). Sur un objet : clic, lecture ou écriture ; clic droit, le plafond suivant (aucun, 64, 512, 4 096) ; Maj + clic, le retirer.
  - Dessous : chaque ami, ce qu'il partage, ses deux derniers mouvements ; puis les liaisons satellite.
- Ce qu'un réseau partage vaut pour tous ses amis. `cut` coupe les liens : les lots déjà partis finissent, puis le lien disparaît. `list` montre les liens et la fin du journal (256 lignes gardées).
- Pas encore codé :
  - le prêt de machines à l'écran (`/nexus share machine` sur la machine) ;
  - la fibre exigée entre les deux réseaux.
- Entre dimensions, `join` crée une liaison satellite (spec 11.1) plutôt qu'un lien d'amis.

## 12. Options désactivées par défaut

| Option | Clé | Effet |
| --- | --- | --- |
| Usure des supports | `wear.enabled` | Un support qui a beaucoup écrit passe en lecture seule. Son contenu reste lisible ; on le vide vers un support neuf. |
| Chaleur renforcée | `heat.multiplier` | Multiplie la chaleur produite (1 par défaut), pour les modpacks qui veulent une vraie contrainte |
| Sans chaleur | `heat.enabled` | Activée par défaut ; peut être coupée entièrement |

## 13. Valeurs de départ

Ces valeurs servent à coder et à tester ; elles seront rééquilibrées en jouant. Les capacités sont des valeurs de jeu, pas des tailles réelles. Capacités et RAM suivent la règle 1 objet = 1 Mo, en multiples binaires.

**Réglage.** Les valeurs déjà codées se règlent dans `config/nexus/balance.toml` et par data pack (clés et ordre de priorité : `conception.md`, « Configuration »). Un changement s'applique en cours de partie sans rien perdre :

- un support plus petit que son contenu garde tout et n'accepte plus rien ;
- un tampon d'énergie au-dessus du nouveau maximum y est ramené ;
- les machines au travail prennent leur nouvelle vitesse et leur nouvelle bande passante ;
- câbles, switchs et faisceaux sont revus au tick suivant.

Le nombre d'emplacements des appareils (2 supports pour le lecteur de bureau, 4 ou 8 serveurs pour une baie, 4 ou 8 supports pour un serveur) ne se règle pas : il fixe la forme des appareils déjà posés et de leurs écrans.

**Supports** (1 Mo = 1 objet ou 1 seau ; pour comparer, un coffre simple contient 1 728 objets)

| Support | Niveau 1 | Niveau 2 | Niveau 3 | Types max |
| --- | --- | --- | --- | --- |
| Disquette | 512 Mo (512 objets) | 1 Go (1 024) | 2 Go (2 048) | 16 |
| CD | 4 Go (4 096) | 8 Go (8 192) | 16 Go (16 384) | 32 |
| Disque dur | 64 Go (65 536) | 256 Go (262 144) | 1 To (1 048 576) | 64 |
| SSD | 4 To (4 194 304) | 16 To (16 777 216) | 64 To (67 108 864) | 128 |

- Chaque niveau double la capacité pour la disquette et le CD, et la multiplie par 4 pour le disque dur et le SSD. Le passage d'une famille à la suivante suit le même rythme.
- Temps de remplissage : une disquette niveau 1 se remplit en 51 s par un lecteur de bureau, et un disque dur niveau 3 en 34 min par un port niveau 3.

**Câbles et switchs**

| Élément | Bande passante | Longueur max |
| --- | --- | --- |
| Cuivre niveau 1 | 10 Mo/s | 16 blocs |
| Cuivre niveau 2 | 100 Mo/s | 32 blocs |
| Cuivre niveau 3 | 1 Go/s | 64 blocs |
| Fibre niveau 1 | 10 Go/s | illimitée |
| Fibre niveau 2 | 100 Go/s | illimitée |
| Switch 8 ports | 1 Go/s interne | — |
| Switch 24 ports | 10 Go/s interne | — |
| Switch 48 ports | 100 Go/s interne | — |

**Machines**

| Machine | Vitesse | Bande passante en activité |
| --- | --- | --- |
| Lecteur de bureau | 10 objets/s | 2 Mo/s |
| PC de bureau (dépôt et retrait) | 64 objets/s | 8 Mo/s |
| Port niveau 1 | 32 objets/s | 4 Mo/s |
| Port niveau 2 | 128 objets/s | 16 Mo/s |
| Port niveau 3 | 512 objets/s | 64 Mo/s |
| Fabricateur niveau 1 | 1 craft/s | 2 Mo/s |
| Fabricateur niveau 2 | 4 crafts/s | 8 Mo/s |
| Fabricateur niveau 3 | 16 crafts/s | 32 Mo/s |

- Les supports, serveurs de stockage et baies ne sont pas des machines : ils ne prennent pas de bande passante. Ce sont les machines qui les lisent et les écrivent.
- Un cuivre niveau 1 fait tourner à pleine vitesse 5 lecteurs, 2 ports niveau 1 ou 1 PC ; un cuivre niveau 2, 6 ports niveau 2 ; un cuivre niveau 3, 16 ports niveau 3. Au-delà, les machines ralentissent quand elles travaillent toutes en même temps : c'est ce qui pousse à passer au câble suivant.

**Calcul**

| Processeur | Cœurs | Lots par seconde et par cœur | Chaleur en activité |
| --- | --- | --- | --- |
| Basique | 2 | 1 | 2 |
| Standard | 4 | 2 | 4 |
| Avancé | 8 | 2 | 8 |
| Pro | 16 | 4 | 16 |
| Serveur | 64 | 4 | 48 |
| Fin de partie | 256 | 8 | 160 |

- Barrettes de RAM : 512 Mo, 2 Go, 8 Go, 32 Go, soit 512 à 32 768 objets en cours dans une commande.
- Fabricateur : 1, 4 puis 16 crafts par seconde selon le niveau.
- Une commande sans progrès passe en « bloqué » au bout de 30 secondes.
- Tout se règle (`balance.toml`) : `fabricator.tier_N.*` et `fabricator.power.*`, `processor.<basic|standard|advanced|pro|server|endgame>.cores` et `.lots_per_second`, `ram.<mb_512|gb_2|gb_8|gb_32>.capacity`, `order.stall_seconds`. Les places d'un serveur de calcul (2 processeurs, 4 barrettes) et les 9 clés d'un fabricateur ne se règlent pas.
- Les serveurs ajoutent leur consommation à celle de leur baie : au repos, stockage 2, calcul 4, réseau 8 FE par tick ; en activité, 1 de plus par support lu ou écrit et par cœur au travail, payé chaque seconde. Réglages : `server.<storage|compute|network>.power`, `server.active_medium.power`, `server.active_core.power`.

**Entrées et sorties**

- Ports : 8, 32 puis 128 objets par opération ; 4 opérations par seconde quand ils travaillent, soit 32, 128 puis 512 objets/s, pour 4, 16 puis 64 Mo/s de bande passante (tableau des machines).
- Bornes Wi-Fi : portée de 32, 64 puis 128 blocs.

**Chaleur** (1 unité = 1 °C au-dessus de 20 °C)

| Source ou module | Valeur |
| --- | --- |
| Disque dur actif | +1 |
| SSD actif | +0,5 |
| Disquette, CD | 0 |
| Dissipation à l'air libre (par baie) | −20 |
| Ventilateur | −20 |
| Radiateur | −40 |
| Ventirad | −60 |
| Watercooling (avec pompe) | −150 |

Exemple : une baie avec deux serveurs de calcul à deux processeurs « Serveur » produit 192, dissipe 20 à l'air libre et monte à 192 °C ; elle se met en pause. Un échangeur avec deux ventirads, un watercooling et une pompe dissipe 270 de plus et la garde à 20 °C.

**Énergie** (FE par tick)

| Appareil | En veille | En activité |
| --- | --- | --- |
| Câble, fibre | 0 | 0 |
| Switch | 2 | 2 |
| Lecteur de bureau, PC | 1 | 2 |
| Baie | 2 | 2 |
| Serveur de stockage | 2 | +1 par support actif |
| Serveur de calcul | 4 | +1 par cœur actif |
| Serveur réseau | 8 | 8 |
| Port | 0 | 4 |
| Fabricateur | 0 | 16 |
| Automate | 0 | 2 |
| Borne Wi-Fi | 4 | 4 |
| Module d'échangeur | 1 | 1 (watercooling : 4) |
| Antenne satellite | 0 | 128 |

- Tampon d'un appareil qui reçoit l'énergie (lecteur de bureau, PC, baie, switch) : 1 000 FE.
- Onduleur : bloc 100 000 FE puis 1 000 000 FE ; module de baie 50 000 FE puis 500 000 FE.
- Smartphone : batterie de 50 000 FE, 1 FE par tick quand il est ouvert.
- Note technique : la capacité `ENERGY` d'Horizon travaille en `u32` ; la réserve interne de Nexus peut dépasser cette limite, mais chaque transfert avec un autre mod doit rester dans un `u32`.

**Recettes** (établi)

Seulement des matériaux vanilla, par étape de la progression : fer, cuivre, redstone, verre et papier pour le bureau ; or et quartz (le silicium des puces) pour la première baie ; diamant pour l'automatisation. Un objet qui en porte d'autres (serveur, support) n'entre dans une recette que par un kit, qui garde son contenu : rien ne peut consommer un serveur plein. Un niveau au-dessus se fait souvent à partir du niveau d'en dessous : le switch 24 ports en assemble trois de 8 ports, la grande baie deux baies.

| Objet | Ingrédients | Donne |
| --- | --- | --- |
| Câble cuivre 10 Mo/s | 3 lingots de cuivre en ligne | 6 |
| Câble cuivre 100 Mo/s | 8 câbles 10 Mo/s autour d'un lingot d'or | 8 |
| Câble cuivre 1 Go/s | 8 câbles 100 Mo/s autour d'un diamant | 8 |
| Fibre 10 Go/s | 6 blocs de verre, une ligne de 3 quartz au milieu | 8 |
| Fibre 100 Go/s | 8 fibres 10 Go/s autour d'un diamant | 8 |
| Faisceau | 8 câbles 10 Mo/s autour d'une ficelle | 8 |
| Switch 8 ports | 3 câbles 10 Mo/s, 4 fer, 1 quartz, 1 redstone | 1 |
| Switch 24 ports | 3 switchs 8 ports, 2 or, 1 bloc de quartz | 1 |
| Switch 48 ports | 2 switchs 24 ports, 2 diamants, 1 bloc de quartz | 1 |
| Lecteur de bureau | 6 fer, 2 redstone, 1 câble 10 Mo/s, le centre vide | 1 |
| PC de bureau | 5 fer, 1 vitre, 2 redstone, 1 câble 10 Mo/s | 1 |
| Baie | 4 fer, 1 barreaux de fer, 2 quartz, 1 bloc de redstone, 1 câble 10 Mo/s | 1 |
| Grande baie | 2 baies, 1 bloc de fer, 2 or | 1 |
| Serveur de stockage | 3 fer, 2 quartz, 1 redstone, 2 or, 1 câble 10 Mo/s | 1 |
| Serveur de stockage avancé | 2 fer, 1 diamant, 2 quartz, 1 bloc de redstone, 2 or, 1 câble 100 Mo/s | 1 |
| Port d'entrée niveau 1 | 1 entonnoir, 2 fer, 2 redstone, 1 câble 10 Mo/s | 1 |
| Port de sortie niveau 1 | 1 dropper, 2 fer, 2 redstone, 1 câble 10 Mo/s | 1 |
| Port niveau 2 | le port niveau 1, 2 or, 2 quartz | 1 |
| Port niveau 3 | le port niveau 2, 2 diamants, 2 blocs de quartz | 1 |
| Disquette 512 Mo | 7 papier, 1 fer, 1 redstone | 1 |
| CD 4 Go | 4 vitres, 4 pépites d'or, 1 quartz | 1 |
| Disque dur 64 Go | 4 fer, 1 or, 2 quartz, 1 diamant, 1 redstone | 1 |
| Kit d'amélioration niveau 2 | 2 or, 2 redstone, 1 fer | 1 |
| Kit d'amélioration niveau 3 | 2 or, 2 quartz, 1 diamant | 1 |
| Support niveau 2 ou 3 | le support du niveau d'en dessous et le kit du niveau visé, n'importe où dans la grille | 1 |
| Clé USB | 1 fer, 1 quartz, 1 redstone en colonne | 4 |
| Clé USB vierge | une clé seule (efface son programme) | 1 |
| Processeur basique | 4 quartz, 4 redstone, 1 or | 1 |
| Processeur standard | le basique, 2 or, 2 blocs de quartz | 1 |
| Processeur avancé | le standard, 2 diamants, 2 blocs de quartz | 1 |
| Processeur pro | l'avancé, 2 émeraudes, 2 diamants | 1 |
| Processeur serveur | 2 pros et 1 lingot de netherite en ligne | 1 |
| Processeur de fin de partie | 2 serveurs et 1 étoile du Nether en ligne | 1 |
| Barrette 512 Mo | 3 redstone, 2 quartz, 1 pépite d'or | 1 |
| Barrette 2 Go, 8 Go, 32 Go | 4 barrettes du niveau d'en dessous | 1 |
| Serveur de calcul | 4 or, 1 quartz, 2 fer, 1 bloc de redstone, 1 câble 10 Mo/s | 1 |
| Fabricateur niveau 1 | 1 crafter, 5 fer, 2 quartz, 1 câble 10 Mo/s | 1 |
| Fabricateur niveau 2 | le niveau 1, 2 or, 2 quartz | 1 |
| Fabricateur niveau 3 | le niveau 2, 2 diamants, 2 blocs de quartz | 1 |
| Onduleur créatif | pas de recette | — |

Chaque recette se débloque dans le livre de recettes quand le joueur ramasse ce qui y mène : le quartz ouvre le CD, la fibre, le switch et la baie ; un câble 10 Mo/s ouvre le lecteur, le PC et les ports.

## 14. Ce qui n'existe pas dans Nexus

Pour éviter de recopier AE2 par réflexe en codant, voici ce qui a été volontairement écarté.

| Dans AE2 | Dans Nexus |
| --- | --- |
| Canaux (8 ou 32 par câble) | Bande passante partagée et longueur de cuivre |
| Contrôleur multibloc | Baie |
| Cellules avec surcoût par type | Supports à capacité nette et types max |
| Cartes d'amélioration | Niveaux d'objets et modules d'échangeur |
| Overflow destruction, cellules qui détruisent | Rien n'est jamais détruit |
| Redémarrage du réseau en panne d'énergie | Mise en pause par priorité |
| P2P et quantum bridge | Fibre et antenne satellite |
| Sous-réseaux bricolés avec storage bus sur interface | Réseaux séparés et partage entre amis |
| Level emitter et redstone | Planificateur |
| Spatial IO | Hors périmètre |
| Météorites, certus, presses | Progression silicium et électronique |
| Armes et outils (matter cannon, charged staff) | Hors périmètre |
