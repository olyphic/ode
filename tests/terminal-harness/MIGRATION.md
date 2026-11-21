# Terminal test migration

Replace Python scenarios in coverage-matched batches. For each batch, map the
existing assertions, run the Rust replacement against a prebuilt application,
then remove the replaced Python code and update the workflow and documentation.
Do not remove a scenario merely because a related unit test exists.

## Completed

- [x] Isolated `portable-pty`/`vt100` harness with bounded waits/captures and
  sanitized failure artifacts.
- [x] Shared synthetic Matrix HTTP fixture, account/storage/removal/recovery and
  upload-failure/ordering/progress scenarios.
- [x] Offline navigation, unread rooms, Space disclosure, drafts, emoji/mention
  completion, attachment review, message actions/reactions, search and paging.
- [x] Form validation/masking and one-transition Continue padding activation.
- [x] Config discovery without `-C`, relative includes/native macOS layering,
  metadata preservation and saved-session restart.
- [x] Unix terminal restoration with independent retained stdin/stdout handles,
  checking `O_NONBLOCK`, termios and alternate-screen cleanup.
- [x] Bounded Kitty graphics inspector with decoded PNG/RGB/RGBA pixels,
  compression/chunking, image generations, placements/deletion and query replies.
- [x] Actual native graphics foundation scenario: exact fixture pixels,
  authenticated download, modal deletion and cached restoration without a send.
- [x] Full Blocks/Kitty image suites: corrupt thumbnail retry, distinct original
  pixels, viewer zoom/pan/fit/release/resize and explicit graphics deletion,
  preserved drafts, and disk cache reuse across process restart without media
  downloads or another password login.
- [x] Public read receipts: exact/live positions, count-only large groups,
  private/self exclusion, readers/member context, filtering, keyboard navigation,
  saved receipt hydration, mixed avatar/initial fallbacks and offline cache reuse.
- [x] Space avatars: disclosure and room navigation, initials, scroll/filter/resize
  clipping, modal occlusion, shared source/cache reuse across restart, and
  text-only operation without avatar requests. Avatar checks cover both unknown
  and known terminal pixel geometry with real decoded alpha/color assertions.
- [x] Videos: native MOV/MP4 frames and playback controls, paused previews,
  generated posters, room detours, fresh-process offline cache reuse, optional
  encoder failure, external fallback availability and private-file cleanup.
- [x] Video uploads: exact original bytes and decoded PNG thumbnail pixels,
  authenticated media/event ordering and matching metadata, no automatic original
  download, optional-encoder failure and no duplicate uploads or sends.
- [x] Rust orchestration and all five Python runner safety contracts, plus output
  limits, cancellation, nonzero/zero-test rejection, exact expected registration,
  normal-exit detached-child cleanup and reaped-PID reuse protection. Retired the
  Python wrapper, safety tests and final shared PTY/Matrix/graphics helpers.

Coverage maps: [accounts/storage](accounts-storage-coverage.md),
[uploads](upload-coverage.md), [widgets/forms](widget-coverage.md),
[config discovery](config-layers-coverage.md), [images](images-coverage.md),
[graphics](graphics-coverage.md), [read receipts](read-receipts-coverage.md),
[Space avatars](space-avatars-coverage.md), [videos](videos-coverage.md),
[video uploads](video-uploads-coverage.md), [driver safety](../test-driver/README.md).

## Terminal scenario status

All former Python terminal scenarios have passing Rust replacements. The exact
inventory is `cases.json`: 33 applicable scenarios on macOS and 32 on Linux.
The one additional macOS case tests native configuration layering. The subsequent
infrastructure/bootstrap migration below also removed the remaining repository-owned
Python files and inline workflow snippets.

Reuse the existing Matrix fixture and Kitty inspector rather than introducing
new independent fixture stacks. Some media fixtures will need additional
endpoint responses; assert observed authenticated requests and actual decoded
pixels so rendering checks cannot pass on labels or stale terminal contents.

## Worktree execution record

This batch used three worker branches and one integration owner, following the
ownership and acceptance plan below. The common harness was checkpointed in
`528685f` and shared video support in `52bed29`; worker commits were integrated
and verified together before Python retirement. This record describes the split
for future batches as well.

### Common base, owned by the integrator

1. Review and locally commit the validated migration changes, including the new
   untracked harness files, coverage maps and Python deletions. Workers must not
   branch from the older HEAD that lacks these changes. No push is required.
2. Establish shared video support in
   `tests/terminal-harness/tests/support/video_flow.rs`: checked-in MOV/MP4 paths,
   synthetic message/media setup, sign-in/restore and private playback-file
   checks. Reuse `account_flow`, the Matrix fixture and the Kitty inspector.
   The former Python upload suite imported the playback suite; the Rust suites
   should both import this support module instead of importing one another.
3. Add only the missing shared capabilities: bounded inspection of uploaded
   fixture bytes/MIME, a controlled child PATH override for an encoder-failure
   shim, and a test helper executable if needed. Keep the child environment
   isolated. Check whether existing Kitty events/pixels already suffice before
   extending the inspector. Add focused tests for new harness behavior.
4. Commit this common API and branch all workers from that exact commit. Resolve
   dependency/manifests/lockfile changes centrally. Preserve one immutable
   prebuilt application for all workers and record its revision/hash.

### Parallel workers

Use sibling directories under `/Users/robb/Code/ode-worktrees/`. Each branch has
one agent, its own Cargo target directory, and separate sanitized artifacts.
Every PTY still gets its own temporary HOME/config/cache/profile and loopback port.

| Worktree / branch | Exclusive implementation files | Coverage and deliverables |
| --- | --- | --- |
| `video-playback` / `test/video-playback` | `tests/terminal-harness/tests/videos.rs`, `tests/terminal-harness/videos-coverage.md` | Port MOV/MP4 posters and playback; actual decoded frames, advancement/pause/seek/restart/mute controls, modal occlusion, drafts, authenticated downloads, generated-poster room changes and fresh-process cache reuse, encoder-failure fallback, external-action availability without launching it, private-file permissions and cleanup. |
| `video-uploads` / `test/video-uploads` | `tests/terminal-harness/tests/video_uploads.rs`, `tests/terminal-harness/video-uploads-coverage.md` | Port native attachment confirmation; exact original bytes/MIME, actual decoded PNG and matching outgoing metadata, both required uploads before the referenced event, thumbnail reuse without original download, encoder failure producing one clean video-only event, authentication, no duplicate sends, preserved draft and cleanup. Do not freeze which of video/thumbnail uploads happens first if both orders are valid. |
| `test-driver` / `test/terminal-driver` | `tests/test-driver/` Rust package and its runner safety tests/docs | Replace Python orchestration responsibilities: bounded output and wall-clock deadlines, interruptions, owned descendant cleanup, sanitized diagnostics, expected-test discovery and exact execution, rejection of empty/zero-test success, child failure propagation. Port all five existing runner safety cases and exercise oversized output explicitly. Provide the CI invocation; leave central workflow edits to the integrator. |

The integrator retains ownership of `matrix.rs`, `kitty.rs`, harness `lib.rs`,
shared support modules, Cargo manifests/lockfile, `.github/workflows/`, central
docs and every Python deletion. A worker requests a shared API change rather
than editing these files independently. Shared fixes land centrally and are
then incorporated into affected worker branches. Production changes, if a real
bug is found, also go through the integrator with a regression case.

Workers use the same pinned Rust/OpenTUI versions and prebuilt application.
Set distinct `CARGO_TARGET_DIR` and `ODE_TEST_ARTIFACTS` paths per worktree;
do not share a writable build directory. Keep build parallelism bounded to avoid
three simultaneous full application builds or timing-sensitive resource pressure.
The positive thumbnail scenarios require real `ffmpeg`; they must not silently
skip in the required automation configuration. Failing-encoder tests use the
owned shim, independent of the host's encoder installation.

### Integration and acceptance

1. Each scenario worker commits a per-assertion parity map and passing targeted
   native PTY tests. Map every old assertion, including dynamically printed PASS
   messages; the wrapper's recognized checkpoint count is not the coverage spec.
2. Merge playback and uploads into the integration branch and run them together
   with all existing terminal scenarios. Incorporate and validate the driver
   against the merged test list. Retain Python until its replacements pass.
3. Remove `smoke-videos.py`, `smoke-video-upload.py` and their three shared Python
   helpers after both scenario suites reach parity. Remove the Python runner
   and safety tests only after the Rust driver's safety tests pass too. Make
   retirement and CI/docs rewiring a separate reviewable integration commit.
4. Verify a fresh application build, workspace tests, all ignored terminal cases,
   strict Clippy, formatting, workflow lint and Windows cross-compilation.
   Use real local Linux execution where available; compilation on Windows is
   not native execution. Hosted CI remains pending while account billing blocks it.
5. Keep worker branches/worktrees until integration is committed and verified;
   remove only clean, fully integrated worktrees. No push is implied by this plan.

### Infrastructure/bootstrap wave: complete

Three isolated workers ported Tuwunel, Linux credentials and OpenTUI setup. The
integrator owned shared subprocess/discovery/redaction helpers, release archive
verification, manifests, workflow rewiring and Python retirement.

- [x] `ode-test-driver tuwunel`: pinned disposable Docker server, bounded readiness,
  actual SDK case discovery/exact execution, custom-command failure/interruption,
  sanitized artifacts and verified removal of container and private profiles.
  See [Tuwunel parity](../tuwunel/DRIVER_PARITY.md).
- [x] `ode-test-driver linux-credentials`: attested private D-Bus session and
  disposable GNOME Keyring, all nine real native checks, lock/restart/item cleanup,
  failure/SIGINT/SIGTERM and early/TERM-resistant daemon teardown tests.
  See [Linux credential driver](../native-credentials/linux-driver.md).
- [x] `ode-opentui-setup`: independent Rust bootstrap, exact pinned checksums and
  header fingerprint, safe bounded archives/HTTP, transactional install and repair,
  cache validation, licenses and protection of unrelated directories. Cold builds
  require no ode/OpenTUI native library. All 19 tests and real pinned installs/cache
  reuse pass on macOS and Linux. See [bootstrap parity](../../tools/opentui-setup/README.md).
- [x] `ode-test-driver verify-package`: replaces inline Python in binary/release
  workflows; requires exactly one archive containing exactly one byte-identical
  built executable, without extracting it. Invalid, duplicate and corrupt inputs
  have Rust regression coverage.

No repository-owned Python test/build driver remains. The Windows credential
driver remains PowerShell; native Windows terminal-runner process ownership is a
separate platform feature. Hosted CI and native Windows execution remain pending.

## Validation limits

Run applicable scenarios locally on macOS and Linux while hosted CI is blocked.
Windows compilation is useful but does not replace native Windows execution.
The macOS native-config test is platform-specific; the Linux workflow must list
and run the XDG case, not silently count the macOS case as executed.

Video/driver integration verification: a fresh application build, 553 workspace
unit/helper tests and all 33 exact terminal scenarios passed locally on macOS.
All 13 runner safety/unit tests also passed natively in the Linux Docker fixture.
These Linux checks exercise process orchestration, not the complete Matrix TUI
suite. Hosted CI execution remains pending; Windows compilation is checked
separately from native Windows execution.

Infrastructure/bootstrap integration verification: 584 workspace tests and all
33 terminal cases pass on macOS. The default-build Tuwunel SDK scenario and both
Docker failure/interruption lifecycle tests pass. Linux runs all nine real Secret
Service checks and five teardown regressions, plus the merged driver's regular
tests. The bootstrap's 19 tests, pinned native install and cache reuse pass on
both macOS and Linux; a cold build without an installed OpenTUI library passes.
Strict workspace Clippy, formatting, workflow lint, Nix package evaluation and
Windows driver/harness compilation pass. Hosted CI and native Windows validation
remain separate pending checks.
