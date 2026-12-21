#!/usr/bin/env bash
# Collect the pinned native video sources used by OpenTUI.
set -euo pipefail
dist=$1
python_bin=${PYTHON:-python3}
read -r native_version revision < tools/release-opentui-source.pin
expected_version=$("$python_bin" -c 'import json; print(json.load(open("vendor/opentui-native.json"))["version"])')
test "$native_version" = "$expected_version"
[[ "$revision" =~ ^[0-9a-f]{40}$ ]]
ffmpeg_version=$("$python_bin" -c 'import json; print(json.load(open("tools/audio-native/ffmpeg.json"))["version"])')
ffmpeg_sha=$("$python_bin" -c 'import json; print(json.load(open("tools/audio-native/ffmpeg.json"))["sha256"])')
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/source"
git init -q "$work/opentui"
git -C "$work/opentui" -c http.lowSpeedLimit=1024 -c http.lowSpeedTime=30 \
  fetch --depth=1 https://github.com/anomalyco/opentui.git "refs/tags/v$native_version"
test "$(git -C "$work/opentui" rev-parse 'FETCH_HEAD^{commit}')" = "$revision"
git -C "$work/opentui" archive --format=tar.gz --prefix=opentui/ 'FETCH_HEAD^{commit}' > "$work/source/opentui.tar.gz"
git archive --format=tar.gz --prefix=ode/ HEAD > "$work/source/ode.tar.gz"

# The helper companion already includes the same upstream FFmpeg archive.
audio=("$dist/"*-audio-source.tar.gz)
tar -xOzf "${audio[0]}" ./native/ffmpeg-source.tar.xz > "$work/source/ffmpeg-$ffmpeg_version.tar.xz"
curl --fail --location --max-time 120 --retry 2 \
  https://github.com/madler/zlib/releases/download/v1.3.2/zlib-1.3.2.tar.gz \
  -o "$work/source/zlib-1.3.2.tar.gz"
(
  cd "$work/source"
  shasum -a 256 -c <<SUMS
$ffmpeg_sha  ffmpeg-$ffmpeg_version.tar.xz
bb329a0a2cd0274d05519d61c667c062e06990d72e125ee2dfa8de64f0119d16  zlib-1.3.2.tar.gz
SUMS
)
cp tools/release-video-relink.md "$work/source/README.md"
cp tools/release-opentui-source.pin "$work/source/opentui-source.pin"
tar -czf "$dist/ode-v$("$python_bin" scripts/release-packages.py version)-video-source.tar.gz" -C "$work/source" .
"$python_bin" scripts/release-packages.py checksums "$dist"
