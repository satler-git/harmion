#!/usr/bin/env bash
# Remove host-side remnants of the retired management Web app and browser OAuth.
#
# The node itself migrates node.json/connection.json and its SQLite schema on
# startup. This script also removes obsolete files outside the node database:
# the harmion-admin symlink, old management UI state, legacy CA/root PEM files,
# and obsolete oauth-identity.json / legacy admin.secret files inside node
# directories.
#
# Dry-run is the default. Pass --apply to delete; browser/system trust stores
# must always be cleaned up manually.
set -euo pipefail

usage() {
    cat <<'EOF'
Usage: cleanup-legacy-admin.sh [options]

Options:
  --apply             Delete the listed obsolete paths (default: dry-run)
  --dry-run           Only print what would be removed
  --home DIR          Home directory (default: $HOME)
  --prefix DIR        Install prefix (default: $HOME/.local)
  --state-dir DIR     Harmion state directory (default: $PREFIX/share/harmion)
  --node DIR          Node directory to inspect for oauth-identity.json
                      (repeatable; default: scan child directories of STATE for
                      node.json)
  -h, --help          Show this help

Removed when present:
  PREFIX/bin/harmion-admin        symlink only; a regular file is left in place
  STATE/admin-ui                  legacy management Web state directory
  HOME/harmion-admin-root.pem     legacy management UI CA root
  HOME/harmion-oauth-root.pem     legacy browser OAuth CA root
  NODE/oauth-identity.json        retired local browser OAuth identity
  NODE/admin.secret               retired bootstrap admin credential file

The script never edits node.json, connection.json or node.db. The new daemon
also removes NODE/admin.secret and revokes legacy admin apps when it starts.
Old CAs imported into browsers or OS trust stores must be removed manually.
EOF
}

die() { echo "cleanup-legacy-admin: $*" >&2; exit 1; }

apply=0
home="${HOME:-}"
prefix=""
state=""
declare -a nodes=()

while (($# > 0)); do
    case "$1" in
        --apply)
            apply=1
            shift
            ;;
        --dry-run)
            apply=0
            shift
            ;;
        --home)
            (($# >= 2)) || die "--home needs a directory"
            home="$2"
            shift 2
            ;;
        --prefix)
            (($# >= 2)) || die "--prefix needs a directory"
            prefix="$2"
            shift 2
            ;;
        --state-dir)
            (($# >= 2)) || die "--state-dir needs a directory"
            state="$2"
            shift 2
            ;;
        --node)
            (($# >= 2)) || die "--node needs a directory"
            nodes+=("$2")
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "unknown option: $1 (try --help)"
            ;;
    esac
done

[[ -n "$home" && "$home" == /* ]] || die "--home must be an absolute directory (set HOME or pass --home)"
prefix="${prefix:-$home/.local}"
state="${state:-$prefix/share/harmion}"
[[ "$prefix" == /* ]] || die "--prefix must be an absolute directory"
[[ "$state" == /* ]] || die "--state-dir must be an absolute directory"

if ((${#nodes[@]} == 0)) && [[ -d "$state" ]]; then
    for dir in "$state"/*; do
        [[ -d "$dir" && -f "$dir/node.json" ]] || continue
        nodes+=("$dir")
    done
fi
if ((${#nodes[@]} > 0)); then
    for dir in "${nodes[@]}"; do
        [[ "$dir" == /* ]] || die "--node must be an absolute directory: $dir"
    done
fi

declare -a targets=()
warned=0
warn() { echo "cleanup-legacy-admin: warning: $*" >&2; warned=1; }

admin_link="$prefix/bin/harmion-admin"
if [[ -L "$admin_link" ]]; then
    targets+=("$admin_link")
elif [[ -e "$admin_link" ]]; then
    warn "leaving non-symlink $admin_link in place; move it manually if obsolete"
fi

admin_ui="$state/admin-ui"
if [[ -L "$admin_ui" || -f "$admin_ui" || -d "$admin_ui" ]]; then
    targets+=("$admin_ui")
fi

for root_pem in "$home/harmion-admin-root.pem" "$home/harmion-oauth-root.pem"; do
    if [[ -L "$root_pem" || -f "$root_pem" ]]; then
        targets+=("$root_pem")
    elif [[ -e "$root_pem" ]]; then
        warn "leaving non-file $root_pem in place"
    fi
done

if ((${#nodes[@]} > 0)); then
    for dir in "${nodes[@]}"; do
        [[ -d "$dir" ]] || continue
        for name in oauth-identity.json admin.secret; do
            legacy="$dir/$name"
            if [[ -L "$legacy" || -f "$legacy" ]]; then
                targets+=("$legacy")
            elif [[ -e "$legacy" ]]; then
                warn "leaving non-file $legacy in place"
            fi
        done
    done
fi

if ((${#targets[@]} == 0)); then
    echo "cleanup-legacy-admin: nothing to remove"
else
    for target in "${targets[@]}"; do
        if ((apply == 0)); then
            echo "would remove: $target"
        else
            if [[ -L "$target" || ! -d "$target" ]]; then
                rm -f -- "$target"
            else
                rm -rf -- "$target"
            fi
            echo "removed: $target"
        fi
    done
    if ((apply == 0)); then
        echo "cleanup-legacy-admin: dry-run only; re-run with --apply to remove"
    fi
fi

cat <<'EOF'
Manual follow-up:
- Remove the old management/OAuth CA roots from browser and OS trust stores.
- Stop any running legacy management Web process outside systemd.
- Update and reconnect local apps; rebuild/reinstall Android apps for the new
  management plane. Node data, owner credentials and Content are preserved.
EOF
exit 0
