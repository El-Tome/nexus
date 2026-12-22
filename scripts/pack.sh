#!/bin/sh
# Construit Nexus et son mod compagnon nexus_testkit (src/testkit/) ensemble, dans une instance
# (nexus-dev par défaut), avec LOI, le visualiseur de recettes (../jei, ou le dossier de $LOI ;
# sans lui, Nexus se construit seul). Le lanceur prend un dossier de mods, sans liens
# symboliques : on en fait une copie.
#
#   scripts/pack.sh              # instance nexus-dev
#   INSTANCE=autre scripts/pack.sh
#
# LAUNCHER se règle par l'environnement ; par défaut, celui de Horizon.app dans ~/Applications.
# La build se fait sur la Nightly installée qui porte l'épingle de horizon-mod.toml, nommée
# (--version) : l'instance la garde même si sa version a été changée ailleurs.
set -e
ROOT=$(cd "$(dirname "$0")/.." && pwd)
PACK=${TMPDIR:-/tmp}/nexus-pack
LAUNCHER=${LAUNCHER:-$HOME/Applications/Horizon.app/Contents/MacOS/horizon-launcher}
VERSIONS="$HOME/Library/Application Support/horizon-launcher/versions"
pin() { sed -n 's/^horizon *= *"\(.*\)"/\1/p' "$1/horizon-mod.toml"; }
PIN=$(pin "$ROOT")
SHORT=$(printf %.7s "$PIN")
BASE=$(ls "$VERSIONS" | grep -E "^(nightly|release)-.*-$SHORT\$" | head -1)
[ -n "$BASE" ] || { echo "Aucune version installée pour Horizon $SHORT : l'installer depuis le lanceur." >&2; exit 1; }
rm -rf "$PACK"
mkdir -p "$PACK"
rsync -a --exclude target --exclude .git --exclude src/testkit --exclude scripts --exclude .horizon "$ROOT/" "$PACK/nexus/"
rsync -a --exclude target --exclude .horizon "$ROOT/src/testkit/" "$PACK/nexus_testkit/"
LOI=${LOI:-$ROOT/../jei}
# Un seul build prend des mods épinglés sur le même Horizon : LOI n'y va que s'il a l'épingle de Nexus.
if [ -f "$LOI/horizon-mod.toml" ]; then
  if [ "$(pin "$LOI")" = "$PIN" ]; then
    rsync -a --exclude target --exclude .git --exclude .horizon --exclude docs "$LOI/" "$PACK/loi/"
  else
    echo "LOI ($LOI) est épinglé sur un autre Horizon que Nexus : construit sans lui." >&2
  fi
fi
"$LAUNCHER" native-build "$PACK" --instance "${INSTANCE:-nexus-dev}" --version "$BASE" --trust-native-code
