#!/usr/bin/env bash
# Stable certificate signing keeps local Accessibility grants valid across builds.
# Defaults to Keebye Dev, isolating its identity from the installed release.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "$(uname -s)" != Darwin ]]; then
  echo "This builder requires macOS." >&2
  exit 1
fi
if [[ -z "${APPLE_SIGNING_IDENTITY:-}" || "$APPLE_SIGNING_IDENTITY" == "-" ]]; then
  echo "Set APPLE_SIGNING_IDENTITY to an existing Apple Development certificate name or SHA-1." >&2
  echo "List identities with: security find-identity -v -p codesigning" >&2
  echo "Ad-hoc signing changes identity each build and invalidates Accessibility grants." >&2
  exit 1
fi
config='{"bundle":{"createUpdaterArtifacts":false}}'
if [[ "${1:-}" == "--app" ]]; then
  shift
elif [[ $# -eq 0 ]]; then
  config='{"identifier":"com.keebye.app.dev","productName":"Keebye Dev","bundle":{"createUpdaterArtifacts":false},"plugins":{"updater":{"endpoints":["http://127.0.0.1:1/keebye-dev-updater-disabled.json"]}}}'
else
  echo "Usage: APPLE_SIGNING_IDENTITY=... bash scripts/build-macos-local.sh [--app]" >&2
  exit 1
fi
if [[ $# -ne 0 ]]; then
  echo "Unexpected arguments." >&2
  exit 1
fi
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-11.0}"
npx tauri build --debug --bundles app --config "$config"
