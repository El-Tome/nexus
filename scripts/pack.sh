#!/bin/sh
# Construit Nexus et son mod compagnon nexus_testkit (src/testkit/) ensemble, dans une instance
# (nexus-dev par défaut). Le lanceur prend un dossier de mods, sans liens symboliques : on en
# fait une copie.
#
#   scripts/pack.sh              # instance nexus-dev
#   INSTANCE=autre scripts/pack.sh
#
# LAUNCHER et HORIZON_LAUNCHER_DEVELOPER_SDK se règlent par l'environnement ; par défaut, ceux
# d'un checkout d'Horizon dans ~/Dev/modMC/horizon.
set -e
ROOT=$(cd "$(dirname "$0")/.." && pwd)
PACK=${TMPDIR:-/tmp}/nexus-pack
LAUNCHER=${LAUNCHER:-$HOME/Dev/modMC/horizon/launcher/target/release/horizon-launcher}
export HORIZON_LAUNCHER_DEVELOPER_SDK=${HORIZON_LAUNCHER_DEVELOPER_SDK:-$HOME/Dev/modMC/horizon/.local/sdk-client}
rm -rf "$PACK"
mkdir -p "$PACK"
rsync -a --exclude target --exclude .git --exclude src/testkit --exclude scripts --exclude .horizon "$ROOT/" "$PACK/nexus/"
rsync -a --exclude target --exclude .horizon "$ROOT/src/testkit/" "$PACK/nexus_testkit/"
"$LAUNCHER" native-build "$PACK" --instance "${INSTANCE:-nexus-dev}" --trust-native-code
