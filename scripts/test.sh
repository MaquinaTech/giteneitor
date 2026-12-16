#!/bin/bash
# Tests of the git engine (Core). Extra arguments go to `swift test` (e.g. `-j 2`, `--filter Parser`).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/scripts/sdk.sh"
cd "$ROOT/Core"

# On a clean build with only the Command Line Tools, the Swift Testing macro plugin is sometimes not ready
# on the first attempts and then works. Only that failure is retried; any other failure stops at once.
FLAKE='external macro implementation type .* could not be found|plugin for module .*Macros.* not found'
LOG="$(mktemp -t giteneitor-test)"
trap 'rm -f "$LOG"' EXIT
for attempt in 1 2 3; do
    if swift test ${SDK_ARGS[@]+"${SDK_ARGS[@]}"} "$@" 2>&1 | tee "$LOG"; then
        exit 0
    fi
    if ! grep -Eq "$FLAKE" "$LOG"; then
        exit 1
    fi
    [[ $attempt -lt 3 ]] && echo "→ Macro plugin not ready; retrying ($((attempt + 1))/3)…" >&2
done
exit 1
