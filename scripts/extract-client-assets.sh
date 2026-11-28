#!/usr/bin/env bash
# Prefer `midgardcp assets pack --client <dir> --out <zip>` (same result, reads the GRFs itself, no rgrf needed);
# this script is for machines without the midgardcp program.
#
# Extracts item icons, item pictures, map pictures and monster pictures from a Ragnarok client for MidgardCP, and
# packs them into <destination>.zip for the staff page "Client assets" (or `midgardcp assets import --from`).
#
#   scripts/extract-client-assets.sh <client folder with DATA.INI> <destination> [itemInfo file…]
#
# itemInfo files (item names, descriptions, which icon an item uses) in priority order, e.g.
# System/iteminfo_import.lua then System/itemInfo_kro.lub; compiled .lub files are decompiled. Without any, the script
# takes the client's System/itemInfo*.lu[ab] when there is exactly one.
#
# Needs RustyGRF's `rgrf` on PATH (or RGRF=/path/to/rgrf). GRFs are read in reverse DATA.INI order so the
# archive with the lowest number (the one the client prefers) is written last and wins. Any other GRF tool
# works too: MidgardCP only needs data/texture/유저인터페이스/{item,collection,map}/*.bmp with Korean file names,
# and for monsters mob/<sprite>.png (one still per monster sprite: action 0, frame 0) plus datainfo/npcidentity.lua and
# datainfo/jobname.lua (decompiled), which say which sprite a monster id uses.
set -euo pipefail

client=${1:?client folder}
dest=${2:?destination}
shift 2
infos=("$@")
rgrf=${RGRF:-rgrf}
command -v "$rgrf" >/dev/null || { echo "rgrf not found (set RGRF=…)" >&2; exit 1; }

ini=$(find "$client" -maxdepth 1 -iname data.ini | head -1)
[[ -n $ini ]] || { echo "no DATA.INI in $client" >&2; exit 1; }

# Lines "N=file.grf" in [Data], sorted by N descending.
mkdir -p "$dest"
tr -d '\r' <"$ini" | awk -F= '/^[0-9]+=/{print $1"\t"$2}' | sort -rn | cut -f2- | while IFS= read -r g; do
  path=$(find "$client" -maxdepth 1 -iname "$g" | head -1)
  [[ -n $path ]] || { echo "skip $g (not found)"; continue; }
  for pat in '*\item\*.bmp' '*\collection\*.bmp' '*\map\*.bmp' '*\sprite\몬스터\*.spr' '*\sprite\몬스터\*.act' \
    '*\datainfo\npcidentity.lub' '*\datainfo\jobname.lub'; do
    "$rgrf" extract --names cp949 -q --overwrite "$path" "$dest" "$pat"
  done
  echo "extracted $g"
done

# Monster stills: the sprite as it stands facing south (what the client shows first).
mkdir -p "$dest/mob"
find "$dest/data" -ipath '*/sprite/몬스터/*' -iname '*.act' -print0 |
  xargs -0 -P "${JOBS:-8}" -I{} sh -c 'n=$(basename "$1" | sed "s/\.[aA][cC][tT]$//" | tr "[:upper:]" "[:lower:]"); "$2" act render -q --action 0 --frame 0 --overwrite -o "$3/mob/$n.png" "$1" >/dev/null 2>&1 || echo "not rendered: $1"' _ {} "$rgrf" "$dest"
echo "rendered $(find "$dest/mob" -name '*.png' | wc -l | tr -d ' ') monster pictures"

# Which sprite a monster uses: the client's datainfo (luafiles514 on clients since 2015, else "lua files").
mkdir -p "$dest/datainfo"
for f in npcidentity jobname; do
  src=$(find "$dest/data" -ipath "*luafiles514*datainfo*" -iname "$f.lub" | head -1)
  [[ -n $src ]] || src=$(find "$dest/data" -iname "$f.lub" | head -1)
  [[ -n $src ]] || { echo "no $f.lub: monsters get no pictures"; continue; }
  # Custom GRFs often carry the plain-text source under the .lub name.
  if [[ $(head -c 4 "$src" | od -An -c | tr -d ' ') == '033Lua' ]]; then
    "$rgrf" lua decompile -q "$src" -o "$dest/datainfo/$f.lua" >/dev/null
  else
    cp "$src" "$dest/datainfo/$f.lua"
  fi
done
is_bytecode() { [[ $(head -c 4 "$1" | od -An -c | tr -d ' ') == '033Lua' ]]; }

# itemInfo, numbered in priority order (the import reads iteminfo/*.lua sorted by name).
if [[ ${#infos[@]} -eq 0 ]]; then
  found=()
  while IFS= read -r -d '' f; do found+=("$f"); done < <(find "$client" -maxdepth 2 -ipath '*/system/iteminfo*.lu[ab]' -print0)
  if [[ ${#found[@]} -eq 1 ]]; then
    infos=("${found[0]}")
  elif [[ ${#found[@]} -gt 1 ]]; then
    printf 'several itemInfo files, name them in priority order as arguments:\n' >&2
    printf '  %s\n' "${found[@]}" >&2
    exit 1
  else
    echo "no itemInfo found: items get no icons (name the files as arguments)" >&2
  fi
fi
rm -rf "$dest/iteminfo"
mkdir -p "$dest/iteminfo"
n=0
for f in ${infos[@]+"${infos[@]}"}; do
  n=$((n + 1))
  out=$(printf '%s/iteminfo/%02d-%s.lua' "$dest" "$n" "$(basename "${f%.*}")")
  if is_bytecode "$f"; then
    "$rgrf" lua decompile -q "$f" -o "$out" >/dev/null
  else
    cp "$f" "$out"
  fi
  echo "itemInfo $n: $f"
done

# The upload: only what the import reads (no sprites, no GRF leftovers).
zip="$(cd "$(dirname "$dest")" && pwd)/$(basename "$dest").zip"
if command -v zip >/dev/null; then
  rm -f "$zip"
  (
    cd "$dest"
    parts=()
    while IFS= read -r -d '' d; do parts+=("$d"); done < <(find data/texture -type d \( -iname item -o -iname collection -o -iname map \) -prune -print0 2>/dev/null)
    for d in mob datainfo iteminfo; do [[ -d $d ]] && parts+=("$d"); done
    zip -qr -X "$zip" "${parts[@]}"
  )
  echo "packed $zip ($(du -h "$zip" | cut -f1)): upload it on the staff page \"Client assets\""
else
  echo "zip not found: pack $dest yourself, or run: midgardcp assets import --from $dest"
fi
