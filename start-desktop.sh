#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$here/scripts/start-app.ps1"
if command -v cygpath >/dev/null 2>&1; then
  script="$(cygpath -w "$script")"
fi
exec powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$script" -Name zim-desktop "$@"
