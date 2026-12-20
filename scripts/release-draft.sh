#!/usr/bin/env bash
set -euo pipefail
cd "$1"
sha256sum --check --strict SHA256SUMS
test "$(gh api "repos/$GITHUB_REPOSITORY/commits/$TAG" --jq .sha)" = "$REVISION"

# Keep existing draft notes on retries. Upload only absent assets.
if ! gh release view "$TAG" --json isDraft > /dev/null; then
  version_flags=()
  if [[ "$TAG" == v0.0.0 || "$TAG" == *-* ]]; then version_flags+=(--prerelease); fi
  note_flags=(--generate-notes)
  if [[ -f ../docs/release-notes/"$TAG".md ]]; then
    note_flags=(--notes-file ../docs/release-notes/"$TAG".md)
    if [[ -n "$(gh release list --exclude-drafts --limit 1 --json tagName --jq '.[].tagName')" ]]; then
      note_flags+=(--generate-notes)
    fi
  fi
  gh release create "$TAG" --verify-tag --draft --title "$TAG" \
    "${version_flags[@]}" "${note_flags[@]}"
fi
test "$(gh release view "$TAG" --json isDraft --jq .isDraft)" = true
release_id=$(gh release view "$TAG" --json databaseId --jq .databaseId)
assets=$(gh api "repos/$GITHUB_REPOSITORY/releases/$release_id/assets?per_page=100")
jq -e 'all(.[]; .name | test("^[a-zA-Z0-9._-]+$"))' <<< "$assets" > /dev/null
while IFS= read -r name; do
  test -f "$name"
done < <(jq -r '.[].name' <<< "$assets")
for file in *; do
  found=$(jq -r --arg name "$file" '.[] | select(.name == $name) | .digest' <<< "$assets")
  if [[ -n "$found" ]]; then
    test "$found" = "sha256:$(sha256sum "$file" | cut -d ' ' -f1)"
  else
    gh release upload "$TAG" "$file"
  fi
done
uploaded=$(gh api "repos/$GITHUB_REPOSITORY/releases/$release_id/assets?per_page=100")
for file in *; do
  found=$(jq -r --arg name "$file" '.[] | select(.name == $name) | .digest' <<< "$uploaded")
  test "$found" = "sha256:$(sha256sum "$file" | cut -d ' ' -f1)"
done
jq -r '.[].name' <<< "$uploaded" | LC_ALL=C sort > "$RUNNER_TEMP/ode-release-assets"
printf '%s\n' * | LC_ALL=C sort | diff - "$RUNNER_TEMP/ode-release-assets"
