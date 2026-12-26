#!/bin/bash

set -euo pipefail

if [ -z "${1:-}" ]; then
  echo "Usage: $0 <output_directory>" >&2
  exit 1
fi

mkdir -p -- "$1"
DIR="$(CDPATH= cd -- "$1" >/dev/null && pwd)"

CDPATH= cd -- "$(dirname -- "$(readlink -f -- "$0")")" >/dev/null

set -x

pushd frontend
trunk build --release
popd

pushd backend
SQLX_OFFLINE=true cargo build --release
popd

staged_assets=()
staged_index=0

cleanup_staged() {
  local rel dst
  for rel in "${staged_assets[@]}"; do
    dst="$DIR/dist/$rel"
    rm -f "$dst.tmp" "$dst.br.tmp"
  done
  if [ "$staged_index" -eq 1 ]; then
    rm -f "$DIR/dist/index.html.tmp" "$DIR/dist/index.html.br.tmp"
  fi
}
trap cleanup_staged EXIT

stage_asset() {
  local rel="$1"
  local src="frontend/dist/$rel"
  local dst="$DIR/dist/$rel"
  mkdir -p "$(dirname "$dst")"
  if ! [ -f "$dst" ] || [ -L "$dst" ] || ! cmp -s "$src" "$dst" || ! [ -f "$dst.br" ] || [ -L "$dst.br" ]; then
    if [ "$rel" = "index.html" ]; then
      staged_index=1
    else
      staged_assets+=("$rel")
    fi
    brotli -f -v -o "$dst.br.tmp" "$src"
    cp -L "$src" "$dst.tmp"
  fi
}

swap_asset() {
  local rel="$1"
  local dst="$DIR/dist/$rel"
  rm -f "$dst.br"
  mv -f "$dst.tmp" "$dst"
  mv -f "$dst.br.tmp" "$dst.br"
}

mkdir -p "$DIR/dist"

mapfile -d '' src_files < <(find -L frontend/dist -type f -printf '%P\0')
wait $!

for rel in "${src_files[@]}"; do
  stage_asset "$rel"
done

for rel in "${staged_assets[@]}"; do
  swap_asset "$rel"
done

if [ "$staged_index" -eq 1 ]; then
  swap_asset "index.html"
fi

mapfile -d '' dst_files < <(find "$DIR/dist" \( -type f -o -type l \) ! -name '*.br' -printf '%P\0')
wait $!
for rel in "${dst_files[@]}"; do
  if ! [ -f "frontend/dist/$rel" ]; then
    rm -f "$DIR/dist/$rel" "$DIR/dist/$rel.br"
  fi
done

mapfile -d '' br_files < <(find "$DIR/dist" \( -type f -o -type l \) -name '*.br' -print0)
wait $!
for br in "${br_files[@]}"; do
  [ -f "${br%.br}" ] || rm -f "$br"
done

find "$DIR/dist" -mindepth 1 -type d -empty -delete

rsync -avL backend/target/release/backend "$DIR"

if ! [ -f "$DIR/db.sqlite" ]; then
  touch "$DIR/db.sqlite"
fi

if ! [ -f "$DIR/.env" ]; then
  echo 'DATABASE_URL="sqlite:./db.sqlite"' >"$DIR/.env"
fi

set +x

echo "Done. After ensuring a configuration file is present, you can run the translation system from $DIR."
