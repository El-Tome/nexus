#!/bin/sh
# Publie les mods pour le PC Windows dans un dossier qu'il lit par le réseau ($NEXUS_WINDOWS,
# par défaut ~/Dev/modMC/nexus-windows, partagé en SMB avec ~/Dev/modMC).
#
#   scripts/windows.sh
#
# 1. scripts/pack.sh construit les mods pour le Mac (Nexus, nexus_testkit et LOI) : s'ils ne
#    compilent pas ici, rien n'est publié.
# 2. Le même dossier de mods est recopié dans mods/, avec HORIZON.txt, la version d'Horizon sur
#    laquelle les compiler (la Nightly de l'épingle de horizon-mod.toml).
# Côté Windows, Jouer.bat (scripts/windows/) les fait compiler par le lanceur Horizon du PC,
# puis lance le jeu : rien n'est compilé pour Windows sur le Mac.
set -e
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT=${NEXUS_WINDOWS:-$HOME/Dev/modMC/nexus-windows}
PACK=${TMPDIR:-/tmp}/nexus-pack
VERSIONS="$HOME/Library/Application Support/horizon-launcher/versions"
PIN=$(sed -n 's/^horizon *= *"\(.*\)"/\1/p' "$ROOT/horizon-mod.toml")
BASE=$(ls "$VERSIONS" | grep -E "^(nightly|release)-.*-$(printf %.7s "$PIN")\$" | head -1)
[ -n "$BASE" ] || { echo "Aucune version installée pour Horizon $PIN." >&2; exit 1; }
mkdir -p "$OUT" "$ROOT/target"

echo "1/2 Mods pour le Mac (scripts/pack.sh)"
if ! "$ROOT/scripts/pack.sh" >"$ROOT/target/windows-pack.log" 2>&1; then
  tail -40 "$ROOT/target/windows-pack.log" >&2
  exit 1
fi
grep -E "^native-.* built" "$ROOT/target/windows-pack.log" | sed 's/^/    /'

echo "2/2 Dossier Windows : $OUT"
# Jouer.bat attend tant que ce fichier existe : il ne copie jamais des mods à moitié posés.
# Après un échec, il reste, et Jouer.bat le signale.
touch "$OUT/MAJ-EN-COURS"
rsync -a --delete "$PACK/" "$OUT/mods/"
printf '%s\r\n' "$BASE" >"$OUT/HORIZON.txt"
COMMIT=$(git -C "$ROOT" rev-parse --short HEAD)
# Seuls comptent les fichiers que pack.sh met dans le mod (ni scripts/, ni docs/).
[ -z "$(git -C "$ROOT" status --porcelain -- . ':!scripts' ':!docs' ':!*.md')" ] || COMMIT="$COMMIT + modifications locales"
MODS=$(ls "$PACK" | tr '\n' ' ')
# VERSION.txt reste en ASCII : la console de Windows l'affiche telle quelle.
printf 'Nexus %s, publie le %s\r\nMods : %s\r\nHorizon : %s\r\n' "$COMMIT" "$(date '+%d/%m/%Y %H:%M')" "$MODS" "$BASE" >"$OUT/VERSION.txt"
# Les scripts Windows, en fins de ligne CRLF (cmd lit mal les sauts d'étiquette sinon).
for f in "$ROOT"/scripts/windows/*; do
  perl -pe 's/\r?\n/\r\n/' "$f" >"$OUT/$(basename "$f")"
done
rm -f "$OUT/MAJ-EN-COURS"
tr -d '\r' <"$OUT/VERSION.txt" | sed 's/^/    /'
