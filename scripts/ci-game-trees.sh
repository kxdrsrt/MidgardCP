#!/usr/bin/env bash
# CI: public rAthena (RATHENA_REF) and OdinGuard (ODINGUARD_REF) next to this repository, where the dev setup expects
# the game trees: ../ro-xAthena-HR and ../ro-xAthena-M-LR (both rAthena here), ../ro-OdinGuard. Developers have the real trees
# there and do not need this. Fetches by commit, so the pinned state is exactly what is tested.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
PARENT=$(dirname "$ROOT")

fetch() { # url ref dir
  if [ ! -d "$3/.git" ]; then
    git init -q "$3"
    git -C "$3" fetch -q --depth 1 "$1" "$2"
    git -C "$3" -c advice.detachedHead=false checkout -q FETCH_HEAD
  fi
  echo "$3 at $(git -C "$3" rev-parse --short HEAD)"
}

fetch https://github.com/rathena/rathena.git "${RATHENA_REF:?}" "$PARENT/rathena"
fetch https://github.com/kxdrsrt/OdinGuard.git "${ODINGUARD_REF:?}" "$PARENT/ro-OdinGuard"
for tree in ro-xAthena-HR ro-xAthena-M-LR; do
  [ -e "$PARENT/$tree" ] || ln -s "$PARENT/rathena" "$PARENT/$tree"
done
