#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
E2E_DIR="$ROOT_DIR/e2e_tests"

SKIP_BUILD=0
BUILD_PROFILE="debug"
PW_ARGS=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    --release)
      BUILD_PROFILE="release"
      shift
      ;;
    *)
      PW_ARGS+=("$1")
      shift
      ;;
  esac
done

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  echo "==> Building backend ($BUILD_PROFILE)..."
  pushd "$ROOT_DIR/backend" >/dev/null
  export SQLX_OFFLINE="${SQLX_OFFLINE:-true}"
  if [[ "$BUILD_PROFILE" == "release" ]]; then
    cargo build --release
  else
    cargo build
  fi
  popd >/dev/null

  echo "==> Building frontend into frontend/dist-e2e ($BUILD_PROFILE)..."
  pushd "$ROOT_DIR/frontend" >/dev/null
  if [[ "$BUILD_PROFILE" == "release" ]]; then
    RUSTFLAGS="--cfg=erase_components" trunk build --release -d dist-e2e
  else
    RUSTFLAGS="--cfg=erase_components" trunk build -d dist-e2e
  fi
  popd >/dev/null
fi

if [[ ! -d "$E2E_DIR/node_modules" ]]; then
  echo "==> Installing e2e_tests npm dependencies..."
  (cd "$E2E_DIR" && npm install)
fi

export E2E_BACKEND_BIN="${E2E_BACKEND_BIN:-$ROOT_DIR/backend/target/$BUILD_PROFILE/backend}"
export E2E_FRONTEND_DIST="${E2E_FRONTEND_DIST:-$ROOT_DIR/frontend/dist-e2e}"

if [[ ! -x "$E2E_BACKEND_BIN" ]]; then
  echo "Backend binary not found or not executable: $E2E_BACKEND_BIN" >&2
  exit 1
fi

if [[ ! -f "$E2E_FRONTEND_DIST/index.html" ]]; then
  echo "Frontend dist not found: $E2E_FRONTEND_DIST/index.html" >&2
  exit 1
fi

echo "==> Running Playwright E2E tests..."
cd "$E2E_DIR"
exec npx playwright test "${PW_ARGS[@]}"
