#!/usr/bin/env bash
# Regression tests for harmion-update --restart harmion-mcp@ selection.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
script="$root/scripts/harmion-update"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

fakebin="$work/fakebin"
mkdir -p "$fakebin"

cat > "$fakebin/nix" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
out=""
previous=""
for arg in "$@"; do
    if [[ "$previous" == "--out-link" ]]; then
        out="$arg"
    fi
    previous="$arg"
done
[[ -n "$out" ]] || { echo "fake nix: missing --out-link" >&2; exit 1; }
store="$FAKE_NIX_STORE/build"
rm -rf "$store"
mkdir -p "$store/bin"
printf '#!/bin/sh\necho "harmiond fake-version"\n' > "$store/bin/harmiond"
chmod 700 "$store/bin/harmiond"
ln -sfn "$store" "$out"
EOF

cat > "$fakebin/nix-store" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
args=("$@")
profile=""
root=""
for ((i = 0; i < ${#args[@]}; i++)); do
    case "${args[$i]}" in
        --add-root) profile="${args[$((i + 1))]}" ;;
        -r) root="${args[$((i + 1))]}" ;;
    esac
done
[[ -n "$profile" && -n "$root" ]] || { echo "fake nix-store: bad arguments" >&2; exit 1; }
ln -sfn "$root" "$profile"
EOF

cat > "$fakebin/rom" <<'EOF'
#!/usr/bin/env bash
exec "$(dirname "$0")/nix" build "$2" --out-link "${!#}"
EOF

cat > "$fakebin/nom" <<'EOF'
#!/usr/bin/env bash
exec "$(dirname "$0")/nix" build "$2" --out-link "${!#}"
EOF

cat > "$fakebin/git" <<'EOF'
#!/usr/bin/env bash
# Treat --from-local as a plain directory and never drive a real repository.
exit 1
EOF

cat > "$fakebin/systemctl" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
while [[ "${1:-}" == "--user" ]]; do
    shift
done
command="${1:-}"
shift || true
state="${FAKE_SYSTEMCTL_STATE:?}"
mkdir -p "$state"
case "$command" in
    cat)
        exit 1
        ;;
    daemon-reload)
        exit 0
        ;;
    list-units)
        [[ -f "$state/list-units" ]] && cat "$state/list-units"
        exit 0
        ;;
    list-unit-files)
        [[ -f "$state/list-unit-files" ]] && cat "$state/list-unit-files"
        exit 0
        ;;
    is-active|is-enabled)
        key="${command#is-}"
        unit="${!#}"
        if [[ -f "$state/$key" ]] && grep -Fxq -- "$unit" "$state/$key"; then
            exit 0
        fi
        [[ "$command" == "is-active" ]] && exit 3
        exit 1
        ;;
    reset-failed|restart)
        printf '%s %s\n' "$command" "${1:-}" >> "$state/calls"
        exit 0
        ;;
    *)
        exit 1
        ;;
esac
EOF

chmod 755 "$fakebin"/*

setup_case() {
    case_dir="$work/$1"
    mkdir -p "$case_dir/home/.local" "$case_dir/source" "$case_dir/systemd"
    : > "$case_dir/systemd/list-units"
    : > "$case_dir/systemd/list-unit-files"
    : > "$case_dir/systemd/active"
    : > "$case_dir/systemd/enabled"
}

run_case() {
    local case_dir="$1"
    shift
    HOME="$case_dir/home" \
    HARMION_PREFIX="$case_dir/home/.local" \
    HARMION_STATE_DIR="$case_dir/home/.local/share/harmion" \
    HARMION_INSTANCE=main \
    XDG_DATA_HOME="$case_dir/home/.local/share" \
    PATH="$fakebin:$PATH" \
    FAKE_NIX_STORE="$case_dir/store" \
    FAKE_SYSTEMCTL_STATE="$case_dir/systemd" \
        bash "$script" --from-local "$case_dir/source" --version test --restart "$@" \
        > "$case_dir/out" 2> "$case_dir/err"
}

assert_file_contains() {
    local file="$1" text="$2"
    grep -Fq -- "$text" "$file"
}

assert_file_lacks() {
    local file="$1" text="$2"
    [[ ! -e "$file" ]] || ! grep -Fq -- "$text" "$file"
}

failures=0
check() {
    local description="$1"
    shift
    if "$@"; then
        echo "ok - $description"
    else
        echo "not ok - $description" >&2
        failures=$((failures + 1))
    fi
}

# An unconfigured host has no active or enabled harmion-mcp@ instance.
setup_case unconfigured
if ! run_case "$work/unconfigured"; then
    echo "harmion-update failed for unconfigured case" >&2
    cat "$work/unconfigured/err" >&2
    exit 1
fi
check "unconfigured: skips restart log" \
    assert_file_contains "$work/unconfigured/err" "no active or enabled harmion-mcp@ instances; skipped restart"
check "unconfigured: no harmion-mcp@ calls" \
    assert_file_lacks "$work/unconfigured/systemd/calls" "harmion-mcp@"

# One active and one enabled instance are restarted; an inactive, disabled
# instance and the template unit are ignored.
setup_case selected
cat > "$work/selected/systemd/list-units" <<'EOF'
harmion-mcp@main.service loaded active running Harmion MCP server (main)
harmion-mcp@stale.service loaded inactive dead Harmion MCP server (stale)
EOF
cat > "$work/selected/systemd/list-unit-files" <<'EOF'
harmion-mcp@.service enabled enabled
harmion-mcp@work.service enabled enabled
harmion-mcp@stale.service disabled disabled
EOF
printf '%s\n' 'harmion-mcp@main.service' > "$work/selected/systemd/active"
printf '%s\n' 'harmion-mcp@work.service' > "$work/selected/systemd/enabled"
if ! run_case "$work/selected"; then
    echo "harmion-update failed for selected case" >&2
    cat "$work/selected/err" >&2
    exit 1
fi
check "selected: active instance reset-failed" \
    assert_file_contains "$work/selected/systemd/calls" "reset-failed harmion-mcp@main.service"
check "selected: active instance restarted" \
    assert_file_contains "$work/selected/systemd/calls" "restart harmion-mcp@main.service"
check "selected: enabled instance reset-failed" \
    assert_file_contains "$work/selected/systemd/calls" "reset-failed harmion-mcp@work.service"
check "selected: enabled instance restarted" \
    assert_file_contains "$work/selected/systemd/calls" "restart harmion-mcp@work.service"
check "selected: inactive/disabled instance skipped" \
    assert_file_lacks "$work/selected/systemd/calls" "harmion-mcp@stale.service"

# Dry-run reports the selected instances without touching them.
setup_case dry
cp "$work/selected/systemd/list-units" "$work/dry/systemd/list-units"
cp "$work/selected/systemd/list-unit-files" "$work/dry/systemd/list-unit-files"
cp "$work/selected/systemd/active" "$work/dry/systemd/active"
cp "$work/selected/systemd/enabled" "$work/dry/systemd/enabled"
if ! run_case "$work/dry" --dry-run; then
    echo "harmion-update failed for dry-run case" >&2
    cat "$work/dry/err" >&2
    exit 1
fi
check "dry-run: reports active instance" \
    assert_file_contains "$work/dry/err" "would restart harmion-mcp@main.service"
check "dry-run: reports enabled instance" \
    assert_file_contains "$work/dry/err" "would restart harmion-mcp@work.service"
check "dry-run: does not report inactive/disabled instance" \
    assert_file_lacks "$work/dry/err" "harmion-mcp@stale.service"
check "dry-run: makes no systemctl restart calls" \
    assert_file_lacks "$work/dry/systemd/calls" "restart harmion-mcp@"

if ((failures > 0)); then
    echo "$failures test(s) failed" >&2
    exit 1
fi
echo "all harmion-update tests passed"
