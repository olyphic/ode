---
kind: results
status: historical
---

# Retire the one-time cache converter

Status: **converter removed; replacement release installed and the converted
profile reopened on macOS. Post-removal Tuwunel and all 40 Linux terminal checks
passed; standalone Linux unit profiles and native Windows coverage remain open.** The user installed
`92c346f` with release SHA-256
`e81a045ef916d11b3b30462cc9a21701fd4b135242b46b3daf09c1bc2857a3fc`.
Metadata-only inspection found the commit manifest, encrypted generations in
both roots, no preparation marker and no flat legacy databases. The user then
confirmed rooms, history and media after a second restart. No credentials or
message contents were read by automation. The running user app was left alone.

The SDK and root retirement slices passed independent review. The removal keeps
all keys, format/version and account binding. The stable cache lock filename is
retained as a cross-build lock identity; it performs no migration. Historical
conversion evidence is preserved in the
[Wave 8 results](../baselines/2026-11-22-cache-encryption.json).

The user selected SDK-supported state/event/media encryption with preservation
of their existing data, and confirmed they are the only user. After the reviewed
Wave 8B build has secured that current setup and the result is verified, remove
the legacy plaintext conversion path immediately. It is not a compatibility
commitment for future users or a reason to retain old credential/config import.

## Cutover and verification gate

Automated validation continues to use synthetic disposable profiles only. The
user-authorized operational cutover below is separate from those test fixtures;
its record contains format/readiness outcomes, not personal message contents.

1. Inventory every retained local profile: one user can have multiple accounts.
   Finish synthetic storage, SDK, app/terminal and applicable platform validation
   and independent review before any personal cutover. Build and install the
   verified release. No personal profile is used as the first conversion test.
   Then convert and verify each retained profile through the steps below before
   deleting the converter, or explicitly record that an unconverted profile will
   be rejected unchanged by the follow-up build.
2. End the old app normally, preserving any in-memory compose draft as needed;
   start the new release with the same configured profile and storage provider.
   No replacement vault, key, device or saved session should be required. Normal
   credential-store authorization or a storage passphrase may still be needed.
3. Confirm that rooms, older history, images/avatars/posters and any existing
   queued/failed uploads are intact. Do not send new real messages merely to test
   conversion. Previously admitted queued sends retain their normal semantics.
4. Confirm the encrypted generation opens and its preparation marker and legacy
   source DB/WAL/journal files have been removed. Successful finalization strips
   the manifest's temporary `legacy` field, preserving its ordinary version and
   generation so retirement needs no second format migration.
5. Restart once more and check restored/offline cached content after normal
   unlock. Record only safe success/failure, binary revision and storage-format
   status, not message contents, credentials or keys. If conversion or cleanup
   is incomplete, retain the converter and repair that state first.

## Removal slice

- Remove plaintext source detection/import, row transformation, legacy-file
  fingerprinting/deletion, source-change conversion retries and their old-format
  compatibility branches.
- Use the normal encrypted-store initializer for a genuinely new account; keep
  encrypted-generation publication and cleanup of owned incomplete initialization.
  An unexpected old plaintext database is rejected unchanged, not silently reset
  or accepted as a missing cache.
- Keep account-scoped key derivation, missing-key checks across both roots,
  wrong-key/format/account validation, non-symlink ownership checks, and the
  encrypted state custom-value fix. These are normal storage safeguards.
- Keep the existing finalized manifest/key domains and encrypted data format.
  Do not invalidate the just-converted profile or generate fresh keys to simplify
  this cleanup. Temporary source-copy schema/codecs can be removed or reduced;
  validators still needed for encrypted stores remain clearly named as validators.
- Remove legacy-conversion-only fixtures/tests after recording their passed
  evidence in the hardening results. Keep tests for encrypted reopen, new-account
  initialization interruption, account isolation, plaintext rejection, malformed
  metadata, missing/wrong keys, queue/media restoration and normal retirement.
- Retain account-scoped plaintext playback workspaces and lease/crash cleanup;
  they are media lifetime management, not a migration path. User exports and
  terminal-owned source files remain outside managed cache cleanup.

The SDK's own ordinary schema migrations are dependency behavior, distinct from
this application-specific plaintext-to-encrypted converter. This slice removes
the latter; it does not delete upstream SDK migrations opportunistically.

## Final checks

Independent review checks that no path can reopen plaintext, regenerate a lost
key, or discard existing encrypted data. Run the workspace, focused SDK/store and
app scenarios, then build/install release and reopen the same converted profile.
No compatibility switch or deprecated CLI/config option is needed. Record the
cutover and removal commits, their validation, and remaining platform limits.


## macOS retirement result

Production revision `303be2840faadb30350c6617d0df66fb6e6e650c` preserves the
converted profile's finalized manifest, account/key domains, schemas and record
format. The installed release is `303be28`, SHA-256
`b160fe6c3131b6ef58dc324fd8de9f18b4dc01646ec0ca93b741fa2851afd38b`.
It passed all 16 selected release scenarios after 873 workspace/295 available
SDK tests, focused store tests, strict lint/format, headless and patch checks.
The two absent upstream SDK-vector exclusions remain explicit.

After the user's current app exited, an owned Rex launch of the installed
converter-free binary reopened the same profile's encrypted state/media stores
and exited zero. There was no new generation/conversion, no flat cache or
preparation marker, and no credential or message-content inspection. The owned
verification tab was closed; the user's other terminal was preserved.

The initial macOS retirement run's recovery timing failure remains recorded
alongside the reviewed bounded-paint wait, five passing account reruns and 16
release checks. The post-removal native macOS SDK Tuwunel retry passes in
6.632 seconds after the bounded Linux job ended and its owned cleanup was
confirmed. Driver exit, private-profile cleanup and exact fixture absence also
pass; the earlier failed-before-readiness attempt remains recorded.

The Linux `303be28` app/SDK build and headless check pass. The normal attempt
then hit its fixed 40-minute cap during the store-test SDK feature/profile
rebuild; it executed no store, driver or terminal tests and remains recorded
as partial. A separately authorized single 15-minute runtime-only lane reused
the built `303be28` app and prebuilt driver without an app/SDK/store rebuild and
**passed all 40 terminal cases** in 4 minutes 39.8 seconds. Its actual303 version/
`b0772c7a…` hash matched before and after, every proof exited cleanly, and all
owned runtime/helper containers and clients were absent/finished at 22:41:22 UTC.

Standalone Linux 16 unit + 1 integration store and optional 36 driver-unit profiles remain unverified.
The capped normal attempt, complete runtime follow-up, `bcc432c` harness identity
and successful native Tuwunel retry are separate records in the baseline.
No production or installed-binary change was made for this evidence closure.
Native Windows ACL/directory durability and hosted-CI billing remain limitations.
