#!/usr/bin/env bash
# Exercise the real Secret Service provider without touching a desktop/user keyring.
set -euo pipefail
umask 077

usage() {
    cat <<'USAGE'
Usage: scripts/test-native-credentials-linux.sh [--test-binary /absolute/path]

Linux only, as an unprivileged user. Requires Rust 1.96, Python 3, timeout,
dbus-run-session, gnome-keyring-daemon and gdbus. Builds the standalone native
credential tests unless a prebuilt Linux test binary is supplied. Every native
test runs against a disposable HOME and private Secret Service bus.
USAGE
}

binary=""
case "${1:-}" in
    --help|-h) usage; exit 0 ;;
    --test-binary)
        [[ $# -eq 2 ]] || { usage >&2; exit 2; }
        binary=$(realpath -- "$2")
        ;;
    "") ;;
    *) usage >&2; exit 2 ;;
esac
[[ $(uname -s) == Linux ]] || { echo "Run this driver on Linux or in its Docker image." >&2; exit 2; }
[[ $(id -u) -ne 0 ]] || { echo "Run the fixture as an unprivileged user." >&2; exit 2; }
for command in python3 timeout dbus-run-session gnome-keyring-daemon gdbus; do
    command -v "$command" >/dev/null || { echo "Missing fixture dependency: $command" >&2; exit 2; }
done

repository=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
fixture=$(mktemp -d "${TMPDIR:-/tmp}/ode-native-credentials.XXXXXX")
cleanup() { rm -rf -- "$fixture"; }
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [[ -z $binary ]]; then
    command -v cargo >/dev/null || { echo "Missing fixture dependency: cargo" >&2; exit 2; }
    export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$fixture/target}"
    export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
    timeout --kill-after=10s 15m cargo test --locked \
        --manifest-path "$repository/tests/native-credentials/Cargo.toml" \
        --no-run --message-format=json > "$fixture/build.json"
    binary=$(python3 - "$fixture/build.json" <<'PY'
import json
import sys
from pathlib import Path
executables = []
for line in Path(sys.argv[1]).read_text().splitlines():
    try:
        item = json.loads(line)
    except ValueError:
        continue
    if (item.get("reason") == "compiler-artifact" and item.get("profile", {}).get("test")
            and item.get("executable")):
        executables.append(item["executable"])
if len(executables) != 1:
    raise SystemExit("Expected exactly one standalone native-credentials test executable")
print(executables[0])
PY
    )
fi
[[ -x $binary ]] || { echo "Native-credentials test executable is not runnable." >&2; exit 2; }

mkdir -p "$fixture"/{home,config,data,cache,state,runtime}
# Deny graphical unlock prompts in this private bus. Locked operations must fail,
# rather than open a window or wait for someone to interact with a desktop.
mkdir -p "$fixture/data/dbus-1/services"
cat > "$fixture/data/dbus-1/services/org.gnome.keyring.SystemPrompter.service" <<'SERVICE'
[D-BUS Service]
Name=org.gnome.keyring.SystemPrompter
Exec=/bin/false
SERVICE

env -u DBUS_SESSION_BUS_ADDRESS -u DBUS_STARTER_ADDRESS -u DBUS_STARTER_BUS_TYPE \
    -u DISPLAY -u WAYLAND_DISPLAY -u GNOME_KEYRING_CONTROL -u GNOME_KEYRING_PID \
    HOME="$fixture/home" XDG_CONFIG_HOME="$fixture/config" XDG_DATA_HOME="$fixture/data" \
    XDG_CACHE_HOME="$fixture/cache" XDG_STATE_HOME="$fixture/state" XDG_RUNTIME_DIR="$fixture/runtime" \
    XDG_DATA_DIRS=/usr/local/share:/usr/share XDG_CONFIG_DIRS=/etc/xdg \
    ODE_NATIVE_TEST_PRIVATE_SESSION=1 ODE_NATIVE_TEST_LOCKED_ITEM="$fixture/locked-item.json" \
    timeout --kill-after=10s 8m dbus-run-session -- bash -euo pipefail -s -- "$binary" "$fixture" <<'SESSION'
binary=$1
fixture=$2
keyring_pid=""
cleanup_session() {
    if [[ -n $keyring_pid ]]; then
        kill "$keyring_pid" 2>/dev/null || true
        wait "$keyring_pid" 2>/dev/null || true
    fi
}
trap cleanup_session EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

run_test() {
    echo "Running native Secret Service test: $1"
    local output="$fixture/$1.log"
    if ! timeout --kill-after=5s 40s "$binary" \
        "provider::tests::$1" --ignored --exact --test-threads=1 --color=never --format=pretty \
        > "$output" 2>&1; then
        cat "$output"
        return 1
    fi
    cat "$output"
    grep -Fxq "test provider::tests::$1 ... ok" "$output" || {
        echo "The exact native test did not execute: $1" >&2
        return 1
    }
}

start_keyring() {
    mkdir -p "$XDG_RUNTIME_DIR/keyring"
    printf '%s' 'ode-disposable-fixture-only' | \
        gnome-keyring-daemon --foreground --unlock --components=secrets \
            --control-directory="$XDG_RUNTIME_DIR/keyring" > "$fixture/keyring.log" 2>&1 &
    keyring_pid=$!
}

wait_keyring() {
    local ready=false owner=""
    for _ in $(seq 1 50); do
        if ! kill -0 "$keyring_pid" 2>/dev/null; then
            echo "Disposable GNOME Keyring exited before Secret Service was ready." >&2
            return 1
        fi
        # Avoid activating a second daemon while our unlocked daemon is starting.
        owner=$(timeout 2s gdbus call --session --dest org.freedesktop.DBus \
            --object-path /org/freedesktop/DBus --method org.freedesktop.DBus.NameHasOwner \
            org.freedesktop.secrets 2>/dev/null) || owner=""
        if [[ $owner == *true* ]] && timeout 2s gdbus call --session --dest org.freedesktop.secrets \
            --object-path /org/freedesktop/secrets \
            --method org.freedesktop.Secret.Service.ReadAlias default > "$fixture/alias.txt" 2>/dev/null \
            && grep -q '/org/freedesktop/secrets/collection/' "$fixture/alias.txt"; then
            ready=true
            break
        fi
        sleep 0.1
    done
    [[ $ready == true ]] || { echo "Disposable Secret Service did not become ready." >&2; return 1; }
    collection=$(python3 - "$fixture/alias.txt" <<'PYTHON'
import re
import sys
from pathlib import Path
match = re.search(r"objectpath '(/org/freedesktop/secrets/collection/[A-Za-z0-9_/]+)'", Path(sys.argv[1]).read_text())
if not match:
    raise SystemExit("Secret Service did not provide a valid default collection")
print(match.group(1))
PYTHON
    )
}

start_keyring
wait_keyring
collection_locked() {
    timeout 3s gdbus call --session --dest org.freedesktop.secrets \
        --object-path "$collection" --method org.freedesktop.DBus.Properties.Get \
        org.freedesktop.Secret.Collection Locked
}
[[ $(collection_locked) == *false* ]] || { echo "Disposable default collection is not unlocked." >&2; exit 1; }

for name in native_disposable_roundtrip native_duplicate_store_preserves_original \
    native_owner_and_key_id_isolation native_malformed_values_rejected native_persists_across_process; do
    run_test "$name"
done

# The unavailable-bus test creates its own bounded invalid-bus child process.
run_test native_linux_unavailable_bus_rejects_access
run_test native_linux_prepare_locked_item

timeout 3s gdbus call --session --dest org.freedesktop.secrets \
    --object-path /org/freedesktop/secrets --method org.freedesktop.Secret.Service.Lock \
    "[objectpath '$collection']" > /dev/null
[[ $(collection_locked) == *true* ]] || { echo "Fixture collection was not locked." >&2; exit 1; }
ODE_NATIVE_TEST_LOCKED_COLLECTION=1 run_test native_linux_locked_collection_rejects_access

# GNOME's --unlock command can leave an already-running collection locked after
# Secret.Service.Lock. Restart the fixture daemon (same private keyring files and
# password), then prove the persisted item still exists by deleting it in the
# cleanup helper, which also verifies a subsequent load returns MissingKey.
kill "$keyring_pid"
wait "$keyring_pid" || true
keyring_pid=""
start_keyring
wait_keyring
[[ $(collection_locked) == *false* ]] || { echo "Fixture collection could not be unlocked for cleanup." >&2; exit 1; }
run_test native_linux_cleanup_locked_item
echo "PASS: real Secret Service roundtrip, duplicate protection, isolation, malformed values, persistence, locked and unavailable cases"
SESSION
