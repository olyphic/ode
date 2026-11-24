---
kind: decision
status: accepted
---

# Cache privacy: Wave 8A decision record

Status: **8A/8B implemented, personal cutover verified and converter-free macOS
release installed/reopened. Post-removal Tuwunel and Linux40 runtime pass;
standalone Linux unit profiles and native Windows coverage remain open.**
The audit itself changed no storage formats, cache contents, account behavior or
installed binary. The user authorized the recommended data-preserving policy and
requested removal of the temporary converter immediately after their retained
profiles are verified; see [the retirement plan](../history/results/cache-converter-retirement.md). Reviewed starting source: `0551116305c302bd803880b5240f3d34a27dbfe9`.
The audit sections use the pinned local Matrix SDK 0.19.1 sources. The original
8A audit inspected no personal accounts, credentials, caches or Downloads. The
final section separately records later synthetic validation and the user-run
operational cutover.

## Recommendation and decision

Prefer **SDK-supported record encryption for state, event and media stores**,
using account-scoped keys derived from the existing vault. Preserve cached
history and queued outgoing work during an explicit one-time conversion. Keep
user exports separate, document exposed metadata, and constrain playback temp
files to their actual lifetime. This is the selected policy; validation results are recorded in the hardening plan.

| Policy | Benefit | Remaining exposure | Relative implementation work |
| --- | --- | --- | --- |
| Retain the current policy | No storage cutover or added encryption cost | Conversation state, cached events, queued sends and normalized media remain readable where stored in plaintext | Small: documentation only |
| Encrypt media records only | Protects cached images, avatars, thumbnails and cached media/upload bodies | State, events and outgoing-message content remain outside cache encryption; exports and temp files remain plaintext | Medium; media conversion must still preserve protected queued-upload data |
| Encrypt all three supported stores (recommended) | Protects stored content across conversation state, events, outgoing queues and media | SQLite structure and selected metadata, config/account identities, logs, exports, active memory and playback temp files remain outside this boundary | Substantial: keys/open guards, lossless multi-store conversion, temp handling and adversarial validation |

This is not a proposal for full SQLite-page encryption or a claim that the whole
application data directory becomes encrypted. SQLCipher, a new master-password
system, live locking, and protection against a compromised running user account
would be separate scopes. The chosen old-data disposition preserves existing data; no reset was authorized.

## Inventory before Wave 8B

Let `DATA` and `CACHE` mean the effective per-profile `dirs.data` and `dirs.cache`
roots. They default to the platform `dirs::data_dir()/ode` and
`dirs::cache_dir()/ode`, independently of Ghostty-style config discovery.
`PROFILE` is the configured profile name, visible in directory names.

| Surface | Location and present protection | Lifetime / privacy consequence |
| --- | --- | --- |
| Saved session | `DATA/profiles/PROFILE/session.json`; authenticated encrypted envelope | Requires the account key; logout removes the session file |
| Vault and lock | Adjacent `vault.json` and `.ode-profile.lock`; vault metadata/check and optional encrypted wrapped master key | Provider, key identifier and account-binding hash remain visible; passphrase wrapping does not encrypt surrounding files |
| Crypto store | `DATA/profiles/PROFILE/sqlite/matrix-sdk-crypto.sqlite3` plus SQLite sidecars; existing guarded encrypted private-record store | Retained after logout/removal to preserve device/encryption identity; not a blanket file/metadata-encryption claim |
| State and queued work | Same data SQLite directory, `matrix-sdk-state.sqlite3` plus sidecars; opened without a key | Room/member/account state and durable outgoing/dependent queues; **not safely disposable** just because server state can be refetched |
| Event cache | `CACHE/profiles/PROFILE/sqlite/matrix-sdk-event-cache.sqlite3` plus sidecars; opened without a key | Stored timeline events and relations, including decrypted encrypted-room content and ordinary unencrypted-room messages; removing it loses available offline history |
| Media cache | Same cache SQLite directory, `matrix-sdk-media.sqlite3` plus sidecars; opened without a key | Normalized decrypted PNG images, avatars and posters, SDK-cached downloads and protected queued-upload media; hashed source keys do not encrypt payloads |
| Playback / encoder input | OS temp `ode-video-*` with allowlisted extension, unpredictable name and private `NamedTempFile` permissions | Contains plaintext media while owned; last `Arc` drop removes it, but crashes can leave it behind |
| Explicit downloads / external playback | Effective `dirs.downloads`, default platform Downloads, sanitized attachment filename and collision suffix | Durable decrypted user export; Open externally also saves a copy here. No logout/removal cleanup; destination permissions follow umask/ACL |
| Config / account discovery | Layered config; `account-state.json` under platform local-data `ode` root or beside explicitly selected config; profile `device.json` | User/homeserver/profile names, last-used/removed profile names, device and OAuth client identifiers remain plaintext metadata |
| Optional logs | Default platform cache `ode/logs/ode-log…`; overrideable logging directory | Off by default; `RUST_LOG` can enable SDK/app logs. Seven rolling files by default, not a byte quota or guaranteed scrubbed content |
| Drafts / decoded graphics | Application and renderer memory | Ordinary compose drafts are kept in process across account switching; durable queued sends are separate. Terminal/GPU copies, scrollback, screenshots, swap and core dumps are not vault-controlled files |
| Pasted / selected source files | Absolute source path supplied by terminal or native file dialog | User/terminal-owned input, not an ode-managed cache; clearing the attachment review does not delete it |

Platform defaults are macOS Application Support for data and Library/Caches for
cache, Linux XDG data/cache roots, and Windows roaming application data for data
and local application data for cache. Configured overrides may point elsewhere;
8B must use resolved paths rather than hard-coded `~/.config` assumptions.

Location and current open decisions:
[config paths](../../src/config/mod.rs#L811),
[platform roots](../../src/config/mod.rs#L645),
[store wiring](../../crates/matrix-store/src/lib.rs#L26),
[session keys](../../src/secrets/mod.rs#L454),
[account-state location](../../src/config/loader.rs#L110),
[public account state](../../src/frontend/accounts.rs#L28),
[device metadata](../../src/config/mod.rs#L929).

## What “locked” currently means

The application unlocks a vault before persistent client creation. The unlocked
account owns a zeroizing master key and the exclusive profile lock; derived SDK
keys and open store handles remain usable while their owning client exists.
Existing account retirement/drain guarantees must continue to hold.

There is no in-session vault-lock command in this scope. Opening the Accounts
picker retains the current connection and key; it is not a lock operation.
Locking the OS credential store after a key has been loaded is not evidence that
ode discarded that key or closed its databases. System credential stores may
also authorize reopening without showing a fresh prompt.

At-rest encryption addresses an observer who can read storage but does not have
the corresponding key. It does not protect plaintext already exposed to an
active process, the terminal, an external player, or prior filesystem snapshots.
Logout is remote session revocation plus local session deletion, not cache
purging or forensic erasure. Removing an account preserves its local stores and
device information; it must not silently acquire a new destructive meaning.

Ownership evidence:
[unlock/profile lock](../../src/secrets/mod.rs#L257),
[key owner](../../src/secrets/mod.rs#L59),
[Accounts picker](../../src/frontend/mod.rs#L193),
[logout](../../src/worker.rs#L3070),
[account removal](../../src/frontend/accounts.rs#L304).

## Media, retention and exports

Image downloads deliberately bypass caching the original in the normalized-image
path, decode/decrypt into memory and store a bounded PNG through the SDK media
store. Generated posters use the same persistent storage. Avatar and poster
synthetic identifiers are stable account/source hashes; absence of raw filenames
in an index is not content confidentiality.

Media retention defaults are 400 MiB total, 20 MiB per file, 60 days idle and a
daily cleanup interval, configurable including explicit opt-outs. Protected
queued-upload data can survive ordinary eviction. These limits are not a strict
quota for all account data or a reason to delete the media database wholesale.
The video LRU holds up to four files / 256 MiB, but a player-held `Arc` can keep
an evicted temp file alive. Normal session/viewer cleanup releases owned files;
there is no established crash-startup temp sweep.

An explicit Download or Open externally action creates a durable decrypted copy
in Downloads. Encryption of SDK media records does not encrypt or revoke that
copy. Preserve the current durable-export behavior unless the selected policy
explicitly changes it; document external playback's export consequence. Never
remove user-selected originals or sweep generic Rex clipboard paths as cache
cleanup. There is no claim of control over player-generated copies or OS previews.

Evidence:
[normalized images](../../src/backend/media.rs#L464),
[image cache write](../../src/backend/image_cache.rs#L98),
[poster keys](../../src/backend/video_poster.rs#L29),
[poster generation](../../src/backend/video_poster.rs#L258),
[private video file](../../src/backend/video.rs#L174),
[video LRU](../../src/backend/video.rs#L270),
[upload encoder input](../../src/backend/video_poster.rs#L315),
[downloads](../../src/backend/runtime.rs#L1484),
[atomic export creation](../../src/backend/runtime.rs#L1550),
[external playback](../../src/backend/runtime.rs#L1615),
[retention defaults](../../src/config/policy.rs#L177),
[logging](../../src/main.rs#L46).

## Pinned SDK capabilities and limits

This section records upstream/pre-8B behavior. The Ode-gated codec added in 8B
encrypts state custom-value payloads as well; the exception below describes the
unpatched SDK and does not apply to Ode stores opened with that feature.

State, event and media stores all expose `open_with_key` and
`open_with_config(SqliteStoreConfig::key)`. Ode supplies its own `StoreConfig`,
so it can give each store a separate derived raw key without changing the crypto
store. The SDK encrypts encoded record values and hashes selected lookup keys;
it opens ordinary SQLite connections, not SQLCipher connections. The raw-key
wrapping path uses HKDF; the passphrase path uses PBKDF2-HMAC-SHA256. This is why
adding a password KDF for each already-random cache key is unnecessary.

**Constructor arguments are not a conversion mechanism.** The shared
`get_or_create_store_cipher` imports stored cipher metadata or creates it when
absent. It does not rewrite preexisting plaintext keys/values. Future keyed
lookups can then miss old rows while those plaintext rows remain on disk. The
private-crypto guard already rejects that situation, but noncrypto constructors
do not provide the same guarantee. Event/media opening can run schema migrations
before cipher authentication. Validate key/format/account and generation state
**before calling SDK constructors**, including during failed-open tests.

Stored event-cache records serialize the entire `TimelineEvent`. Its decrypted
variant contains decrypted application event data, and replacement supports
undecryptable-to-decrypted transitions. Encrypting wire traffic alone does not
protect this local history. Current Ode search filters decoded message bodies
and senders already loaded in memory; record encryption should preserve that
behavior after unlock. It does not add indexed search across all offline history.

SDK record encryption deliberately leaves some information visible:

- Database schemas/table names, sizes, record/ciphertext lengths, counts and
  structural relationships; event chunk topology and relation types.
- Queue transaction IDs, priority/order and timestamps; thread subscription
  status/bump timestamps. Queue content, dependent parent keys and serialized
  wedge errors use encrypted value paths when the key is enabled.
- Media access timestamps and retention-protection flags; retention policy and
  last-cleanup values in ordinary metadata KV. Media size checks use encoded
  byte length, so encryption overhead can affect precise retention boundaries.
- **State custom-value payloads are an exception:** custom keys are encoded,
  but value bytes are written directly. No active application state-custom-value
  call or sliding-sync path was found in Ode's normal sync source. The SDK's
  sliding-sync list cache does use that API. OAuth's custom session-hash manager
  uses the crypto store, not this state-store exception. Any sensitive custom
  values found during conversion, or introduced by a future caller, need a
  specifically reviewed protection path; an unclassified blob must not be
  silently treated as protected or discarded.

Encoded fields are encrypted before SQL binding, so their new DB/WAL records
contain ciphertext. That does not encrypt all metadata or remove plaintext from
old pages, journals, backups and snapshots. WAL checkpointing is not an erasure
guarantee. Neither encrypted record structure nor a new filename proves that
all old plaintext copies have been removed.

Evidence:
[state raw-key API](../../vendor/matrix-sdk-sqlite/src/state_store.rs#L113),
[event raw-key API](../../vendor/matrix-sdk-sqlite/src/event_cache_store.rs#L198),
[media raw-key API](../../vendor/matrix-sdk-sqlite/src/media_store.rs#L112),
[cipher creation/import](../../vendor/matrix-sdk-sqlite/src/utils.rs#L597),
[record/lookup encoding](../../vendor/matrix-sdk-sqlite/src/utils.rs#L746),
[existing crypto guard](../../vendor/matrix-sdk-sqlite/src/crypto_guard.rs#L102),
[event serialization](../../vendor/matrix-sdk-sqlite/src/event_cache_store.rs#L90),
[queue serialization](../../vendor/matrix-sdk-sqlite/src/state_store.rs#L2050),
[queue errors](../../vendor/matrix-sdk-sqlite/src/state_store.rs#L2170),
[state custom-value exception](../../vendor/matrix-sdk-sqlite/src/state_store.rs#L1972),
[SDK sliding-sync caller](../../vendor/matrix-sdk/src/sliding_sync/cache.rs#L92),
[OAuth crypto-store manager](../../vendor/matrix-sdk/src/authentication/oauth/mod.rs#L348),
[media encoded size/protection](../../vendor/matrix-sdk-sqlite/src/media_store.rs#L498),
[current search](../../src/frontend/ui.rs#L2074).
The additional locked registry sources are `matrix-sdk-store-encryption` 0.19.1
(`src/lib.rs`, raw wrapping at 661, passphrase derivation at 651, encryption at
490) and `matrix-sdk-common` 0.19.1 (`src/deserialized_responses.rs`, decrypted
variant at 920). These are source observations, not runtime coverage claims.

## Wave 8B contract and split

1. **Keys and storage opening.** Add versioned, purpose-separated state/event/media
   keys derived from the same account master using distinct HKDF labels. Keep
   the existing session and crypto derivations/formats unchanged. Use supported
   raw-key entry points where appropriate, rather than adding a passphrase KDF
   per cache. Account identity, key ownership, profile-lock and retirement rules
   apply to every handle. Refuse wrong-key, mismatched, partial or unknown-format
   stores without wiping, replacement keys or plaintext fallback. Perform
   preflight before constructors that could migrate schemas. Classify custom
   state blobs and cover sensitive values explicitly. Review the contract before
   implementation.
2. **Explicit old-data cutover.** Existing plaintext stores must not simply be
   reopened with a key. Build a versioned, validated encrypted destination with
   a table-aware conversion or supported SDK roundtrip, preserving room state,
   offline events/relations, queue transaction IDs/dependencies/failure state,
   protected upload bodies, protection flags and retention timestamps/state. Do not assume a generic SDK
   export/import facility exists. Inventory every serialized and indexed column
   before implementing conversion. No SDK upgrade is bundled with the cutover.
3. **Crash-safe publication.** Quiesce/drain the account and close all handles;
   hold its profile lock while preparing and validating all selected stores.
   Data and cache roots can be on separate filesystems, so three independent
   renames are not an atomic commit. Use a versioned commit record/generation
   protocol with durable preparation and one publication point; test recovery
   at every boundary. Until publication, originals remain authoritative; after
   publication, never silently fall back to old plaintext. Remove obsolete
   plaintext files/sidecars only after verified publication under an explicit
   cleanup policy. Ordinary removal is not forensic erasure.
4. **Temporary-file lifetime.** Keep plaintext decoder inputs private, account-
   scoped and owned until the decoder/encoder fully exits. Define an owned-temp
   directory/marker and crash-recovery cleanup protocol before adding any sweep;
   prove it cannot remove live files, another account/process's files, exports,
   symlinks or arbitrary user input. Do not promise that active playback can
   operate without plaintext being available to its decoder.
5. **Integration and measurements.** Validate offline access, search, live sync,
   galleries/avatars/posters, queue restore/retry/cancel and account switching.
   Compare startup/unlock, media-cache read/decode and room navigation against
   the same pre-change workloads. Check peak disk use during conversion and
   reclaim, not just final DB size. Independent slice and integration review
   precede release build/install and applicable local platform smoke tests.

The application coordinator owns key/open/publication APIs. After that contract
is frozen, storage conversion, temp-media lifetime, and synthetic adversarial
coverage can be separate worktrees. SDK changes, if needed for a narrow
conversion seam, receive their own reproduction and behavioral tests. Shared
Cargo/runtime validation stays serialized. This is more work than changing
three constructor arguments; the preservation and failure guarantees dominate.

An explicit user-approved reset is a possible alternate old-data disposition,
not the recommendation. It must enumerate lost offline history and queued work,
prevent accidental sends and retain the crypto store. Retaining a plaintext
backup instead preserves access but leaves that copy exposed; it cannot be
reported as a fully completed privacy cutover. The existing no-legacy-import
policy for credentials is not permission to erase application data.

## Required evidence before calling 8B complete

- Synthetic content/key canaries in main DBs, WAL/journals and temporary/staging
  files; inspect while live and after close. Reopen with the correct key and
  compare semantic data, rather than treating an unreadable file as success.
- Wrong/missing keys, corrupted/missing manifests and partial stores fail closed
  without mutation, data loss, automatic regeneration or silent fallback.
- Foreign account/store substitution, configured root changes, same-path aliases,
  non-owned directories and symlinks cannot bypass ownership boundaries.
- Queued text, uploads and dependent sends survive conversion/restart with
  transaction identity, dependency/ready-parent keys, wedge errors, priority,
  ordering and creation times intact; protected media references/bytes and
  retention access times/flags match; no startup/resume duplicate sends.
- Interrupted preparation, disk-full/fsync/rename failure and crash at each
  publication/cleanup boundary preserve one coherent recoverable generation.
- Current private crypto identity, room keys, saved-session provider and refresh
  retirement behavior remain unchanged. Offline content remains available after
  successful conversion and unlock.
- Normal/cancelled/crashed media workflows account for owned plaintext temp files;
  exports and user/terminal-owned source files remain explicit exclusions.
- Comparable performance/disk measurements, strict lint/format and applicable
  macOS/Linux terminal checks; Windows validation is still conditional on a
  usable native runner. No cross-platform claim based on compilation alone.

## Validation and decision gate

8A is a source/design audit. No production files changed and no tests were run
for this documentation-only slice; Wave 7's validation remains historical.
Independent media/source and SDK/storage audits agree on the recommendation.
Contract review found no blocking architectural issue; its required corrections
(decrypted event history, custom-value exception, constructor preflight, metadata
limits and complete queue/media preservation) are incorporated above. Remaining
uncertainty is runtime behavior and conversion feasibility, which 8B must prove;
source review is not a completed encryption implementation.
The user selected all three stores with preservation. Implementation now uses
purpose-separated account keys, strict preflight and a staged generation with
one authenticated publication point. The manifest is bound to account/version,
not absolute paths, so intact relocated stores remain usable with the original
keys. Completed cleanup removes temporary legacy metadata from the manifest.
The custom-state-value exception in the pinned upstream source is closed by the
Ode feature's record codec. No private-crypto or credential conversion is added.
Startup record authentication scans protected payloads one record at a time;
measure its cost with realistic media rather than assuming encryption is free.
There is no performance improvement promised by this wave. Final validation and
platform limitations belong to the Wave 8B results; personal cutover follows
synthetic validation.


## Measured 8B result and operational cutover

The [recorded validation and measurements](../history/baselines/2026-11-22-cache-encryption.json)
cover core `8590662`, the corrected video harness at `92c346f`, available SDK
regressions, Tuwunel, macOS and all 40 Linux terminal cases. The initial four
macOS failures and corrected helper/reruns remain recorded rather than hidden.
The user installed the exact release, completed the sole retained profile's
cutover and confirmed its content after a second restart. The one-time converter
is now removed from source; the following build preserves its finalized format.

Measured on `92c346f` before converter retirement, the optimized 128 MiB media fixture took 2.15 seconds for its one-time conversion
and about twice the logical disk space before publication. Final logical size
was 134,619,576 bytes versus 134,549,504 before. Authenticating/reopening the
encrypted generation plus media store took 245–247 ms; reading all 128 MiB took
222–237 ms versus 61 ms plaintext. These are SDK operation timings, not a
whole-app startup or vault-unlock latency claim, peak allocated disk or peak RAM.

On the matched 100-room text workload, all six new idle windows were
0.828/0.664/0.794% before navigation and 0.761/0.794/0.794% afterward, normalized
to one core. Mean CPU was 0.773% versus the earlier 0.684%. The workload passed,
but five windows exceeded the former 0.75% target; that budget is **not passed**
by this measurement. Zero key queries/uploads and zero text-workload media
requests were observed in the timed windows. One process per revision, sequential
windows and centisecond CPU counters limit attribution; ordinary user apps were
open, including the newly installed personal client. No builds/platform jobs
overlapped these windows. Keep the observed privacy cost visible rather than
claiming Wave 7's budget survived unchanged or selecting a more favorable repeat.


After converter retirement, `303be28` passed 873 workspace and 295 available SDK
tests, the macOS release checks and the installed-profile reopen. The initial
macOS recovery-case failure remains recorded alongside the reviewed bounded
masking wait and passing reruns. The native macOS SDK Tuwunel retry passes in
6.632 seconds with fixture/private-profile cleanup verified. Linux `303be28` app/SDK
compilation and headless checking pass; its normal run then reaches the fixed
40-minute cap during the store-test SDK rebuild, before any tests execute.
A separate bounded runtime-only lane reuses that same `303be28` binary and prebuilt
driver, without an app/SDK/store rebuild, and passes all 40 current terminal cases
in 4 minutes 39.8 seconds with every case exiting cleanly and owned cleanup verified.
Standalone Linux 16 unit + 1 integration store and optional 36 driver-unit profiles remain unexecuted.
The baseline keeps the partial normal attempt and successful follow-up separate,
with `303be28` production and `bcc432c` harness identities. No additional privacy-format,
production or installed-binary change is part of this evidence finalization.
