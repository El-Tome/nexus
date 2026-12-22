#!/bin/sh
# Met à jour Nexus pour Windows dans un dossier que le PC Windows lit par le réseau
# ($NEXUS_WINDOWS, par défaut ~/Dev/modMC/nexus-windows, partagé en SMB avec ~/Dev/modMC).
#
#   scripts/windows.sh
#
# Le dossier garde le jeu de base (Horizon compilé pour Windows, ressources de Minecraft préparées)
# et un monde de départ ; seuls les mods changent d'une fois sur l'autre :
#   1. scripts/pack.sh construit les mods pour le Mac, dans l'instance nexus-dev ;
#   2. le même espace de build est recompilé pour x86_64-pc-windows-gnu contre le SDK Windows
#      d'Horizon, avec le lanceur en wrapper rustc, comme le lanceur le fait pour le Mac ;
#   3. les DLL, native-mods.json et les sources des mods (assets, textes) remplacent les anciens.
# Côté Windows, Jouer.bat recopie le jeu en local puis le lance (voir scripts/windows/).
#
# Prérequis : la cible x86_64-pc-windows-gnu du rustup 1.99.1, MinGW (brew install mingw-w64) et
# le SDK Windows d'Horizon dans $HORIZON/.local/sdk-client-win (docs/dev.md, « Tester sous
# Windows »).
set -e
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT=${NEXUS_WINDOWS:-$HOME/Dev/modMC/nexus-windows}
HORIZON=${HORIZON:-$HOME/Dev/modMC/horizon}
SDKW=${SDKW:-$HORIZON/.local/sdk-client-win}
LAUNCHER=${LAUNCHER:-$HORIZON/launcher/target/release/horizon-launcher}
TOOLCHAIN=${TOOLCHAIN:-$HOME/.rustup/toolchains/1.99.1-aarch64-apple-darwin}
DATA="$HOME/Library/Application Support/horizon-launcher"
WORK=$ROOT/target/windows
PIN=$(sed -n 's/^horizon *= *"\(.*\)"/\1/p' "$ROOT/horizon-mod.toml")

[ -x "$OUT/Horizon/horizon-client.exe" ] || { echo "Pas de jeu de base Windows dans $OUT/Horizon." >&2; exit 1; }
[ "$(cat "$OUT/base.txt" 2>/dev/null)" = "$PIN" ] || {
  echo "Le jeu de base de $OUT n'est pas l'Horizon $PIN de Nexus : il faut le reconstruire." >&2
  exit 1
}
[ -d "$SDKW/deps" ] || { echo "Pas de SDK Windows dans $SDKW." >&2; exit 1; }
mkdir -p "$WORK"

pack() {
  if ! "$ROOT/scripts/pack.sh" >"$WORK/pack.log" 2>&1; then
    tail -40 "$WORK/pack.log" >&2
    exit 1
  fi
  VERSION=$(sed -n 's/^\(native-[0-9a-f]*-[0-9a-f]*\) built.*/\1/p' "$WORK/pack.log" | tail -1)
  [ -n "$VERSION" ] || { tail -20 "$WORK/pack.log" >&2; echo "Version construite introuvable." >&2; exit 1; }
  VDIR="$DATA/versions/$VERSION"
}

# L'espace de build du Mac qui a produit la version : ses mods, et leurs fichiers tels que la
# version les a, aux réécritures du lanceur près (les Cargo.toml, et le point d'entrée ajouté à
# la fin de src/lib.rs). Sans lui, find_stage sort en 3.
find_stage() {
  python3 - "$DATA" "$VDIR" "$PIN" <<'EOF'
import glob, json, os, sys
data, vdir, pin = sys.argv[1:]
mods = sorted(m["id"] for m in json.load(open(os.path.join(vdir, "native-mods.json")))["mods"])
def same(stage):
    if sorted(os.listdir(os.path.join(stage, "native-api"))) != mods:
        return False
    for mod in mods:
        source = os.path.join(vdir, "horizon-native-mods", mod)
        for folder, _, files in os.walk(source):
            for name in files:
                rel = os.path.relpath(os.path.join(folder, name), source)
                if name == "Cargo.toml":
                    continue
                staged = os.path.join(stage, "native-api", mod, rel)
                if not os.path.isfile(staged):
                    return False
                want, got = open(os.path.join(source, rel), "rb").read(), open(staged, "rb").read()
                if got != want and not (rel == os.path.join("src", "lib.rs") and got.startswith(want)):
                    return False
    return True
pattern = os.path.join(data, "native", "prebuilt-build", pin[:12] + "-*", "stage-*", "Cargo.toml")
stages = [os.path.dirname(p) for p in glob.glob(pattern)]
found = [s for s in stages if same(s)]
if not found:
    sys.exit(3)
print(max(found, key=lambda s: os.path.getmtime(os.path.join(s, "Cargo.toml"))))
EOF
}

echo "1/3 Mods pour le Mac (scripts/pack.sh)"
pack
echo "    $VERSION"
STAGE=$(find_stage) || {
  [ $? -eq 3 ] || exit 1
  # La version était déjà construite (« Up to date ») et l'espace de build a servi depuis à
  # d'autres mods : on retire la marque d'installation pour que le lanceur la recompile.
  echo "    espace de build réutilisé depuis : recompilation pour le Mac"
  # Le lanceur ne voit alors plus la version de l'instance : la base se nomme (--version).
  OLD=$VDIR
  BASE=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["base"])' "$OLD/native-mods.json")
  mv "$OLD/.installed" "$OLD/.installed.windows"
  trap '[ -e "$OLD/.installed" ] || mv "$OLD/.installed.windows" "$OLD/.installed"' EXIT
  HORIZON_LAUNCHER_DEVELOPER_SDK=${HORIZON_LAUNCHER_DEVELOPER_SDK:-$HORIZON/.local/sdk-client} \
    "$LAUNCHER" native-build "${TMPDIR:-/tmp}/nexus-pack" --instance "${INSTANCE:-nexus-dev}" \
    --trust-native-code --version "$BASE" >"$WORK/pack.log" 2>&1 || { tail -20 "$WORK/pack.log" >&2; exit 1; }
  trap - EXIT
  rm -f "$OLD/.installed.windows"
  grep -q "^$VERSION built" "$WORK/pack.log" || { tail -20 "$WORK/pack.log" >&2; exit 1; }
  STAGE=$(find_stage) || { echo "Pas d'espace de build pour $VERSION." >&2; exit 1; }
}

echo "2/3 Mods pour Windows"
python3 - "$DATA" "$STAGE" "$SDKW" "$TOOLCHAIN/bin/rustc" "$WORK/stage" <<'EOF'
import glob, json, os, subprocess, sys
data, stage, sdkw, rustc, dest = sys.argv[1:]

# Copie à un chemin fixe : cargo y reprend ses builds incrémentaux d'une fois sur l'autre.
subprocess.run(["rsync", "-a", "--delete", "--exclude", "target", "--exclude", "sdk-args-*",
                "--exclude", "rustc-plan.json", "--exclude", "cargo-messages.jsonl",
                stage + "/", dest + "/"], check=True)
# Les correctifs de crates viennent du SDK Windows.
cargo = os.path.join(dest, "Cargo.toml")
text = open(cargo).read()
mac_patches = os.path.join(data, "native", "prebuilt-package", "patches")
if mac_patches in text:
    open(cargo, "w").write(text.replace(mac_patches, os.path.join(sdkw, "patches")))

# Le plan rustc du Mac, crate par crate, pointé sur les bibliothèques du SDK Windows.
deps = os.path.join(sdkw, "deps")
def windows(path):
    name = os.path.basename(path)
    if name.endswith(".dylib"):
        found = [os.path.join(deps, name[3:-len(".dylib")] + ".dll")]
    else:
        crate = name[3:].rsplit("-", 1)[0]
        found = glob.glob(os.path.join(deps, f"lib{crate}-*.rmeta"))
    if len(found) != 1 or not os.path.isfile(found[0]):
        sys.exit(f"SDK Windows : pas d'équivalent unique de {name} ({found})")
    return found[0]
mac = json.load(open(os.path.join(stage, "rustc-plan.json")))
crates = {}
for path, crate in mac["crates"].items():
    here = os.path.normpath(os.path.join(dest, os.path.relpath(path, stage)))
    crates[here] = {"externs": {k: windows(v) for k, v in crate["externs"].items()}, "link_args": []}
plan = {"rustc": rustc, "target": "x86_64-pc-windows-gnu", "cache_wrapper": None,
        "workspace_wrapper": None, "search": [deps, os.path.join(sdkw, "host")],
        "native": os.path.join(sdkw, "native"), "crates": crates}
json.dump(plan, open(os.path.join(dest, "rustc-plan.json"), "w"), indent=2)
EOF

(cd / && env -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS -u RUSTUP_TOOLCHAIN -u RUSTC_WORKSPACE_WRAPPER \
  CARGO_HOME="$DATA/cargo" \
  HORIZON_NATIVE_REGISTRY_RUSTC_PLAN="$WORK/stage/rustc-plan.json" \
  RUSTC="$TOOLCHAIN/bin/rustc" RUSTC_WRAPPER="$LAUNCHER" \
  PATH="$TOOLCHAIN/bin:/opt/homebrew/bin:/usr/bin:/bin" \
  "$TOOLCHAIN/bin/cargo" build --manifest-path "$WORK/stage/Cargo.toml" --workspace --lib --offline \
    --locked --release --target x86_64-pc-windows-gnu --target-dir "$WORK/target" \
  >"$WORK/cargo.log" 2>&1) || { grep -E '^(error|warning: unused)' -A6 "$WORK/cargo.log" | head -60 >&2; exit 1; }

echo "3/3 Dossier Windows : $OUT"
# Jouer.bat attend tant que ce fichier existe : il ne copie jamais une version à moitié posée.
# Après un échec, il reste, et Jouer.bat le signale au lieu de lancer un jeu dépareillé.
touch "$OUT/MAJ-EN-COURS"
rsync -a --delete "$VDIR/horizon-native-mods/" "$OUT/Horizon/horizon-native-mods/"
COMMIT=$(git -C "$ROOT" rev-parse --short HEAD)
# Seuls comptent les fichiers que pack.sh met dans le mod (ni scripts/, ni docs/).
[ -z "$(git -C "$ROOT" status --porcelain -- . ':!scripts' ':!docs' ':!*.md')" ] || COMMIT="$COMMIT + modifications locales"
python3 - "$VDIR" "$WORK/target/x86_64-pc-windows-gnu/release" "$OUT" "$COMMIT" <<'EOF'
import datetime, hashlib, json, os, shutil, sys
vdir, built, out, commit = sys.argv[1:]
horizon = os.path.join(out, "Horizon")
listing = json.load(open(os.path.join(vdir, "native-mods.json")))
before = json.load(open(os.path.join(horizon, "native-mods.json")))
for lib in listing["libraries"]:
    dll = lib["file"][len("lib"):-len(".dylib")] + ".dll"
    part = os.path.join(horizon, dll + ".part")
    shutil.copyfile(os.path.join(built, dll), part)
    os.replace(part, os.path.join(horizon, dll))
    lib["file"] = dll
    lib["sha256"] = hashlib.sha256(open(os.path.join(horizon, dll), "rb").read()).hexdigest()
kept = {lib["file"] for lib in listing["libraries"]}
for lib in before["libraries"]:
    if lib["file"] not in kept and os.path.exists(os.path.join(horizon, lib["file"])):
        os.remove(os.path.join(horizon, lib["file"]))
listing["rust_target"] = "x86_64-pc-windows-gnu"
json.dump(listing, open(os.path.join(horizon, "native-mods.json"), "w"))
mods = ", ".join(f"{m['id']} {m['version']}" for m in listing["mods"])
when = datetime.datetime.now().strftime("%d/%m/%Y %H:%M")
open(os.path.join(out, "VERSION.txt"), "w").write(
    f"Nexus {commit}, construit le {when}\r\nMods : {mods}\r\n")
print("    " + mods)
EOF
# VERSION.txt reste en ASCII : la console de Windows l'affiche telle quelle.
# Les scripts Windows, en fins de ligne CRLF (cmd lit mal les sauts d'étiquette sinon).
for f in "$ROOT"/scripts/windows/*; do
  perl -pe 's/\r?\n/\r\n/' "$f" >"$OUT/$(basename "$f")"
done
rm -f "$OUT/MAJ-EN-COURS"
tr -d '\r' <"$OUT/VERSION.txt"
