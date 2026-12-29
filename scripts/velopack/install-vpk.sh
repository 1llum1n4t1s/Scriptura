#!/usr/bin/env bash
set -euo pipefail
: "${CI_ROOT:?}" "${GITHUB_PATH:?}" "${GITHUB_ENV:?}"

if ! command -v dotnet >/dev/null; then
  curl -fsSL https://dot.net/v1/dotnet-install.sh -o "$CI_ROOT/tools/dotnet-install.sh"
  bash "$CI_ROOT/tools/dotnet-install.sh" --channel 10.0 --install-dir "$CI_ROOT/tools/dotnet"
  printf '%s\n' "$CI_ROOT/tools/dotnet" >> "$GITHUB_PATH"
  printf 'DOTNET_ROOT=%s\n' "$CI_ROOT/tools/dotnet" >> "$GITHUB_ENV"
  export PATH="$CI_ROOT/tools/dotnet:$PATH" DOTNET_ROOT="$CI_ROOT/tools/dotnet"
fi
dotnet --version
if [[ -z "${DOTNET_ROOT:-}" ]]; then
  DOTNET_ROOT="$(dirname "$(python3 -c 'import os, shutil; print(os.path.realpath(shutil.which("dotnet")))')")"
  export DOTNET_ROOT
  printf 'DOTNET_ROOT=%s\n' "$DOTNET_ROOT" >> "$GITHUB_ENV"
fi
echo "DOTNET_ROOT=$DOTNET_ROOT"
vpk_version="$(curl -fsSL https://api.nuget.org/v3-flatcontainer/vpk/index.json | python3 -c 'import json, sys; print([v for v in json.load(sys.stdin)["versions"] if "-" not in v][-1])')"
echo "vpk latest stable: $vpk_version"
dotnet tool install vpk --version "$vpk_version" --tool-path "$CI_ROOT/tools/vpk"
printf '%s\n' "$CI_ROOT/tools/vpk" >> "$GITHUB_PATH"
help="$("$CI_ROOT/tools/vpk/vpk" --skip-updates --help 2>&1 | sed $'s/\x1b\\[[0-9;]*m//g')"
grep -qF "Velopack CLI $vpk_version" <<<"$help" || { printf '%s\n' "$help"; exit 1; }
