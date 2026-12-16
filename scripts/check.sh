#!/bin/bash
# Everything CI checks: the Core tests and a full app build. Extra arguments go to `swift test`.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
"$ROOT/scripts/test.sh" "$@"
"$ROOT/scripts/build-app.sh"
