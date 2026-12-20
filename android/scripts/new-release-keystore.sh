#!/usr/bin/env bash
# One-time release key creation for one app. Store the generated file in
# 1Password and keep a backup; losing it means no future updates with the same
# application id.
#
# Usage:
#   new-release-keystore.sh [--app MODULE] [--register] [OUT]
#
#   --app MODULE   app module in android/release-apps.toml (default: app)
#   --register     create the 1Password item from the new key and verify it
#   OUT            keystore path (default: target/release-keystore/<name>-release.jks)
#
# The item title and the file name come from the app's
# entry in android/release-apps.toml, so adding an app needs only that entry
# and a version file (docs/ops/shipping.md §3.1).
#
# Environment: OP_VAULT (default: harmion), OP_BIN, HARMION_KEY_ALIAS,
# HARMION_DNAME, HARMION_KEYSTORE_PASSWORD. Without a password the key gets a
# random one.
set -euo pipefail
# The generated keystore and the temporary directory hold signing material.
umask 077

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "${repo_root}"

die() { echo "$*" >&2; exit 1; }

usage() {
    sed -n '2,/^set -euo pipefail$/p' "${BASH_SOURCE[0]}" | sed '$d'
}

app="app"
out=""
register=false
while [[ $# -gt 0 ]]; do
    case "$1" in
        --app)
            [[ -n "${2:-}" ]] || die "--app needs a module name"
            app="$2"
            shift 2
            ;;
        --app=*)
            app="${1#*=}"
            shift
            ;;
        --register)
            register=true
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        -*)
            die "unknown option: $1 (try --help)"
            ;;
        *)
            out="$1"
            shift
            ;;
    esac
done

manifest="android/release-apps.toml"
[[ -f "$manifest" ]] || die "missing $manifest"
command -v python3 >/dev/null 2>&1 || die "python3 is required"

manifest_fields="$(
    python3 - "$app" "$manifest" <<'PY'
import shlex
import sys
import tomllib

module, path = sys.argv[1], sys.argv[2]
with open(path, "rb") as handle:
    data = tomllib.load(handle)
for entry in data.get("app", []):
    if entry["module"] == module:
        print(f"TITLE={shlex.quote(entry.get('op_item', ''))}")
        break
else:
    raise SystemExit(f"no app module {module} in {path}")
PY
)" || exit 1
eval "$manifest_fields"
[[ -n "$TITLE" ]] || die "app $app has no op_item in $manifest"

# "Folio release keystore" -> folio / Folio.
slug="${TITLE% release keystore}"
slug="${slug,,}"
[[ "$slug" =~ ^[a-z][a-z0-9]*$ ]] ||
    die "cannot derive a name from op_item: $TITLE"
display="${slug^}"

vault="${OP_VAULT:-harmion}"
alias="${HARMION_KEY_ALIAS:-harmion}"
if [[ "$slug" == harmion ]]; then
    dname="${HARMION_DNAME:-CN=Harmion, O=Satler, C=JP}"
else
    dname="${HARMION_DNAME:-CN=Harmion ${display}, O=Satler, C=JP}"
fi
[[ -n "$out" ]] || out="target/release-keystore/${slug}-release.jks"

if [[ -e "$out" ]]; then
    die "refusing to overwrite $out"
fi
mkdir -p "$(dirname "$out")"

if [[ -n "${HARMION_KEYSTORE_PASSWORD:-}" ]]; then
    password="$HARMION_KEYSTORE_PASSWORD"
else
    # od avoids the SIGPIPE that `tr | head` would cause under pipefail.
    password="$(od -An -tx1 -N20 /dev/urandom | tr -d ' \n')"
fi

work="$(mktemp -d)"
chmod 700 "$work"
cleanup() { rm -rf "$work"; }
trap cleanup EXIT

KEYTOOL_STORE_PASS="$password" KEYTOOL_KEY_PASS="$password" keytool -genkeypair \
    -keystore "$out" \
    -storetype PKCS12 \
    -alias "$alias" \
    -keyalg RSA \
    -keysize 4096 \
    -validity 10000 \
    -dname "$dname" \
    -storepass:env KEYTOOL_STORE_PASS \
    -keypass:env KEYTOOL_KEY_PASS >/dev/null

KEYTOOL_STORE_PASS="$password" keytool -exportcert -keystore "$out" -alias "$alias" \
    -storepass:env KEYTOOL_STORE_PASS -file "$work/cert.der" >/dev/null
sha="$(sha256sum "$work/cert.der" | awk '{print $1}')"

if $register; then
    if [[ -n "${OP_BIN:-}" ]]; then
        op_bin="$OP_BIN"
    elif [[ -x /run/wrappers/bin/op ]]; then
        # The system wrapper owns the desktop-app integration.
        op_bin=/run/wrappers/bin/op
    else
        op_bin="$(command -v op || true)"
    fi
    [[ -n "$op_bin" ]] || die "1Password CLI not found; install it or set OP_BIN"
    command -v jq >/dev/null 2>&1 || die "jq is required for --register"

    if timeout 60 "$op_bin" item get "$TITLE" --vault "$vault" >/dev/null 2>&1; then
        die "1Password item already exists: $vault/$TITLE; pick another op_item"
    fi

    echo "Creating 1Password item $vault/$TITLE..." >&2
    timeout 180 "$op_bin" document create "$out" --title "$TITLE" \
        --vault "$vault" >/dev/null
    timeout 120 "$op_bin" item edit "$TITLE" --vault "$vault" \
        "pass=$password" "key psas=$password" "alias=$alias" \
        "cert_sha256=$sha" >/dev/null

    echo "Verifying the entered item..." >&2
    timeout 180 "$op_bin" document get "$TITLE" --vault "$vault" \
        --out-file "$work/fetched.jks"
    local_sha="$(sha256sum "$out" | awk '{print $1}')"
    fetched_sha="$(sha256sum "$work/fetched.jks" | awk '{print $1}')"
    [[ "$local_sha" == "$fetched_sha" ]] ||
        die "keystore bytes in 1Password do not match $out"

    KEYTOOL_STORE_PASS="$password" keytool -exportcert -keystore "$work/fetched.jks" -alias "$alias" \
        -storepass:env KEYTOOL_STORE_PASS -file "$work/fetched.der" >/dev/null
    fetched_cert="$(sha256sum "$work/fetched.der" | awk '{print $1}')"
    [[ "$fetched_cert" == "$sha" ]] ||
        die "certificate from the 1Password keystore does not match ($fetched_cert != $sha)"

    item_json="$(timeout 60 "$op_bin" item get "$TITLE" --vault "$vault" --format=json)"
    read_field() {
        jq -r --arg label "$1" \
            'first(.fields[] | select(.label == $label) | .value) // empty' \
            <<<"$item_json"
    }
    [[ "$(read_field pass)" == "$password" ]] ||
        die "pass field in 1Password does not match the keystore password"
    [[ "$(read_field "key psas")" == "$password" ]] ||
        die "key psas field in 1Password does not match the keystore password"
    [[ "$(read_field alias)" == "$alias" ]] ||
        die "alias field in 1Password does not match ($alias)"
    [[ "$(read_field cert_sha256)" == "$sha" ]] ||
        die "cert_sha256 field in 1Password does not match ($sha)"

    cat >&2 <<MSG

Created ${out}
1Password: ${vault}/${TITLE}
alias: ${alias}
certificate SHA-256: ${sha}

Keep an offline backup (the .jks and the pass / key psas fields). This key
signs every update for the application id.
MSG
else
    cat >&2 <<MSG

Created ${out}
alias: ${alias}
password: ${password}
certificate SHA-256: ${sha}

Store it in 1Password now:
  op document create "${out}" --title "${TITLE}" --vault "${vault}"
  op item edit "${TITLE}" --vault "${vault}" \\
    "pass=${password}" "key psas=${password}" "alias=${alias}" "cert_sha256=${sha}"

Keep an offline backup. This key signs every update for the application id.
MSG
fi
