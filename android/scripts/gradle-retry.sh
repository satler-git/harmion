#!/usr/bin/env bash
# Run Gradle from android/ with retries for transient repository failures.
#
# Gradle caches a failed module lookup for hours, so a plain retry in the same
# Gradle home repeats the cached failure; refresh dependencies on retry and
# back off long enough for a repository or CDN blip to clear.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

for attempt in 1 2 3 4; do
    refresh=()
    if ((attempt > 1)); then
        refresh=(--refresh-dependencies)
    fi
    if gradle --no-daemon "$@" "${refresh[@]}"; then
        exit 0
    fi
    if ((attempt == 4)); then
        echo "gradle failed after 4 attempts" >&2
        exit 1
    fi
    sleep $((30 * 2 ** (attempt - 1)))
done
