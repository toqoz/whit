#!/usr/bin/env bash
# Start XcodeGen from its real path. Through a link, as in a Nix profile, it
# cannot find its setting presets and writes a project without a product name.
set -euo pipefail
generator=$(type -P xcodegen) || { echo "Put xcodegen on PATH" >&2; exit 1; }
exec "$(realpath "$generator")" "$@"
