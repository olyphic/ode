#!/usr/bin/env bash
# Disposable real-server integration tests. Requires Docker, Python 3 and the pinned Rust toolchain.
set -euo pipefail
umask 077

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# Official multi-platform v2.0.0 index, verified with docker buildx imagetools inspect.
# https://github.com/matrix-construct/tuwunel/releases/tag/v2.0.0
image='ghcr.io/matrix-construct/tuwunel:v2.0.0@sha256:3dde1e9b3503c68218f95415ec3ebff522bd945065ba76019d408543540d1730'
default_command=false
if [[ "${1:-}" == '--' ]]; then
    shift
    [[ $# -gt 0 ]] || { echo 'Expected a command after --.' >&2; exit 1; }
elif [[ $# -gt 0 ]]; then
    echo 'Usage: scripts/test-tuwunel.sh [-- command [arguments...]]' >&2
    exit 1
else
    default_command=true
fi
for executable in docker python3; do
    command -v "$executable" >/dev/null || { echo "Missing required command: $executable" >&2; exit 1; }
done
docker info >/dev/null 2>&1 || { echo 'Docker daemon is unavailable.' >&2; exit 1; }
work=$(mktemp -d "${TMPDIR:-/tmp}/ode-tuwunel.XXXXXXXX")
name="ode-tuwunel-$$-$(date +%s)"
artifacts="$repo/target/test-artifacts/$name"
mkdir -p "$artifacts" "$work/profiles"
export ODE_TUWUNEL_REGISTRATION_TOKEN
ODE_TUWUNEL_REGISTRATION_TOKEN=$(python3 -c 'import secrets; print(secrets.token_hex(24))')
export ODE_TUWUNEL_SERVER_NAME='tuwunel.test'
export ODE_TUWUNEL_PROFILE_ROOT="$work/profiles"
export ODE_TUWUNEL_ARTIFACTS="$artifacts"
cleanup() {
    result=$?
    set +e
    trap - EXIT INT TERM
    # Artifacts contain only synthetic test data. Redact even the disposable registration token.
    docker logs "$name" >"$work/server.log" 2>&1 || true
    python3 - "$work/server.log" "$artifacts/server.log" <<'PY'
import os, pathlib, re, sys
text = pathlib.Path(sys.argv[1]).read_text(errors='replace')
text = text.replace(os.environ['ODE_TUWUNEL_REGISTRATION_TOKEN'], '[REDACTED]')
text = text.replace('disposable-local-test-password-never-a-real-account', '[REDACTED]')
text = re.sub(r'(?i)(Bearer\s+)\S+', r'\1[REDACTED]', text)
text = re.sub(r'("(?:access_token|refresh_token|password|token)"\s*:\s*)"[^"]*"', r'\1"[REDACTED]"', text)
pathlib.Path(sys.argv[2]).write_text(text)
PY
    docker rm -f "$name" >/dev/null 2>&1 || true
    rm -rf "$work"
    echo "Tuwunel test artifacts: $artifacts"
    exit "$result"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if $default_command; then
    command -v cargo >/dev/null || { echo 'Missing required command: cargo' >&2; exit 1; }
    # Compile before starting the server; its lifecycle timeout measures tests, not dependencies.
    cd "$repo"
    build_result=0
    cargo test --locked -p ode-tuwunel-tests --test real_server --no-run --message-format=json \
        >"$work/build.jsonl" 2>"$artifacts/build.log" || build_result=$?
    python3 - "$work/build.jsonl" "$artifacts/build.log" <<'PY_DIAGNOSTICS'
import json, pathlib, sys
with pathlib.Path(sys.argv[2]).open('a') as output:
    for line in pathlib.Path(sys.argv[1]).read_text().splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if event.get('reason') == 'compiler-message':
            output.write(event.get('message', {}).get('rendered') or '')
PY_DIAGNOSTICS
    if [[ "$build_result" -ne 0 ]]; then
        cat "$artifacts/build.log" >&2
        exit "$build_result"
    fi
    test_binary=$(python3 - "$work/build.jsonl" <<'PY_BINARY'
import json, pathlib, sys
binaries = [event['executable'] for line in pathlib.Path(sys.argv[1]).read_text().splitlines()
            if (event := json.loads(line)).get('reason') == 'compiler-artifact'
            and event.get('target', {}).get('name') == 'real_server' and event.get('executable')]
if len(binaries) != 1:
    raise SystemExit('Expected exactly one real-server test executable.')
print(binaries[0])
PY_BINARY
)
    test_name='real_accounts_sync_messages_media_spaces_and_encrypted_store_restart'
    "$test_binary" --list --format terse >"$artifacts/test-list.txt"
    if ! python3 - "$artifacts/test-list.txt" "$test_name" <<'PY_LIST'
import pathlib, sys
if sys.argv[2] + ': test' not in pathlib.Path(sys.argv[1]).read_text().splitlines():
    raise SystemExit('The expected real-server test was not registered.')
PY_LIST
    then
        exit 1
    fi
    set -- "$test_binary" --ignored --exact "$test_name" --nocapture --test-threads=1
fi

cat >"$work/tuwunel.toml" <<EOF_CONFIG
[global]
server_name = "$ODE_TUWUNEL_SERVER_NAME"
database_path = "/var/lib/tuwunel"
log = "warn"
[global.http.listen]
address = ["0.0.0.0"]
port = 8008
[global.federation]
enable = false
[global.media]
# The disposable filesystem is intentionally smaller than the production 1 GiB reserve.
upload_min_free_space = "32 MiB"
[global.registration]
enable = true
token = "$ODE_TUWUNEL_REGISTRATION_TOKEN"
grant_admin_to_first_user = false
displayname_suffix = ""
EOF_CONFIG
# No host ports beyond loopback, no persistent volume, and no account data outside this run.
docker run --detach --name "$name" --cpus 2 --memory 2g \
    --publish 127.0.0.1::8008 \
    --tmpfs /var/lib/tuwunel:rw,nosuid,noexec,size=512m,mode=1777 \
    --mount "type=bind,source=$work/tuwunel.toml,target=/etc/tuwunel-test.toml,readonly" \
    "$image" --config /etc/tuwunel-test.toml >"$artifacts/container-id"
port=$(docker port "$name" 8008/tcp | sed -n 's/^127\.0\.0\.1://p')
[[ "$port" =~ ^[0-9]+$ ]] || { echo 'Docker did not allocate a loopback port.' >&2; exit 1; }
export ODE_TUWUNEL_URL="http://127.0.0.1:$port"
printf '%s\n' "$image" >"$artifacts/image.txt"
printf '%s\n' "$ODE_TUWUNEL_URL" >"$artifacts/server-url.txt"

python3 - "$name" <<'PY'
import json, os, subprocess, sys, time, urllib.request
url = os.environ['ODE_TUWUNEL_URL'] + '/_matrix/client/versions'
end = time.monotonic() + 90
while time.monotonic() < end:
    if subprocess.run(['docker', 'inspect', '-f', '{{.State.Running}}', sys.argv[1]], capture_output=True, text=True).stdout.strip() != 'true':
        raise SystemExit('Tuwunel exited before becoming healthy; see server.log.')
    try:
        with urllib.request.urlopen(url, timeout=2) as response:
            versions = json.load(response)['versions']
            if any(v.startswith('v1.') for v in versions):
                print('Disposable Tuwunel ready:', os.environ['ODE_TUWUNEL_URL'])
                break
    except (OSError, ValueError, KeyError):
        pass
    time.sleep(0.25)
else:
    raise SystemExit('Tuwunel did not become healthy within 90 seconds.')
PY

cd "$repo"
# Portable timeout also reaps the whole test process group; no GNU timeout dependency on macOS.
python3 - "$@" <<'PY' 2>&1 | tee "$artifacts/tests.log"
import os, re, signal, subprocess, sys, threading
child = subprocess.Popen(sys.argv[1:], start_new_session=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
def output():
    for line in child.stdout:
        line = line.replace(os.environ['ODE_TUWUNEL_REGISTRATION_TOKEN'], '[REDACTED]')
        line = line.replace('disposable-local-test-password-never-a-real-account', '[REDACTED]')
        line = re.sub(r'(?i)(Bearer\s+)\S+', r'\1[REDACTED]', line)
        line = re.sub(r'("(?:access_token|refresh_token|password|token)"\s*:\s*)"[^"]*"', r'\1"[REDACTED]"', line)
        print(line, end='', flush=True)
reader = threading.Thread(target=output, daemon=True)
reader.start()
def interrupted(signum, frame):
    raise KeyboardInterrupt
signal.signal(signal.SIGTERM, interrupted)
try:
    result = child.wait(timeout=300)
except (subprocess.TimeoutExpired, KeyboardInterrupt):
    os.killpg(child.pid, signal.SIGTERM)
    try:
        child.wait(timeout=5)
    except subprocess.TimeoutExpired:
        os.killpg(child.pid, signal.SIGKILL)
        child.wait()
    raise SystemExit('Integration command exceeded its timeout or was interrupted.')
reader.join(timeout=5)
raise SystemExit(result)
PY
if $default_command; then
    python3 - "$artifacts/tests.log" <<'PY_RESULT'
import pathlib, re, sys
text = pathlib.Path(sys.argv[1]).read_text()
if not re.search(r'test result: ok\. 1 passed; 0 failed;', text):
    raise SystemExit('The real-server test did not report exactly one passing test.')
PY_RESULT
fi
