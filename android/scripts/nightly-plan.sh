#!/usr/bin/env bash
# Print one matrix entry per app changed since its last published nightly.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
height=$(git rev-list --count HEAD)
for app in node mote folio; do
    module=$app
    if [[ $app == node ]]; then module=app; fi
    previous=$(git tag --merged HEAD --list "$app-v*-nightly.*" --sort=-version:refname | sed -n '1p')
    inputs=("android/$module" android/sdk android/scripts android/licenses android/gradle
            ':(glob)android/*.kts' android/gradle.properties android/release-apps.toml
            Cargo.lock Cargo.toml crates contracts flake.nix flake.lock .cargo
            .github/workflows/release-android.yml)
    if [[ -n $previous ]] && git diff --quiet "$previous" HEAD -- "${inputs[@]}"; then
        continue
    fi
    version=$(sed -n 's/^versionName=//p' "android/$module/version.properties")
    jq -cn --arg tag "$app-v$version-nightly.$height" '{tag:$tag}'
done | jq -sc '{include:.}'
