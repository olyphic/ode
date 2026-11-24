---
kind: results
status: historical
---

# Wave 4 platform validation

Implementation checkpoint, 2026-11-22. Runtime results below must distinguish
native execution, cross-compilation, and configured CI. A workflow definition is
not evidence that a Windows or hosted job ran successfully.

## Changes

- The independent-stdio PTY probe now captures actual `termios` state before and
  after ode exits, in addition to the existing blocking-file flags. Both inherited
  open descriptions are checked for portable input/output/control/local flags,
  control characters, and input/output speeds. The test rejects an incomplete
  report; comparing raw struct bytes would incorrectly include platform padding.
  The existing ignored scenario remains registered under its original name and
  exercises both demo and sign-in shutdown.
- Main CI checks `--no-default-features --features bundled` on its existing Linux,
  macOS, and Windows native runners. This checks the application without desktop
  integrations; it does not claim a separate terminal-free backend target.
- Terminal smoke CI now has separate Linux and macOS jobs, with ffmpeg installed
  on each host. Each uses the same bounded Rust driver and applicable case
  inventory, with separate caches and sanitized failure artifacts. Linux video
  fixtures install PulseAudio and use an owned, private clocked null sink. The
  native audio engine still runs, including pause/seek/mute assertions; no sound
  card, user audio server, or desktop session is contacted. Other terminal
  scenarios do not start the audio daemon. Its owned guard kills/reaps it on
  normal exit, setup failure, and test failure.
- The existing real Linux Secret Service and native Windows Credential Manager
  jobs remain separate from terminal tests. The canonical production credential
  library from 4A.1 is used; no mock provider substitutes for native execution.

Existing media coverage is retained rather than duplicated. Backend tests cover
extractor cancellation/reaping, excessive output, interrupted upload preparation,
and release of private originals. Terminal cases cover native MP4/MOV playback,
poster/cache restoration, failed optional encoding, outgoing thumbnails, and
private playback-file cleanup on quit.

## Reusable local Linux execution

The Linux fixture builds the real application and verifies the pinned native
OpenTUI release, checks the no-desktop build and runner safety tests, then runs
the applicable complete Rust terminal inventory. It uses Rust 1.96.1 on Debian
Bookworm as an unprivileged user, with read-only source and separate Cargo,
target, and native-artifact volumes. No personal profiles, credential bus, or
desktop session is mounted. The container and Rust driver both impose deadlines.
The native installation uses `/work/native/current`, a child of its mounted
volume, so verified atomic activation can rename the installation directory.
The memory-bounded local fixture builds one crate at a time and omits DWARF debug
symbols in dev/test artifacts; debug assertions and overflow checks remain on.
This is functional platform validation, not an optimized performance measurement.

```sh
docker build -f tests/platforms/Dockerfile.linux \
  -t ode-linux-platform:wave4 tests/platforms
docker run --rm --init --cpus=2 --memory=6g --memory-swap=6g \
  --mount type=bind,src="../../%24PWD",dst=/src,readonly \
  --mount type=volume,src=ode-platform-cargo,dst=/work/cargo \
  --mount type=volume,src=ode-platform-target,dst=/work/target \
  --mount type=volume,src=ode-platform-native,dst=/work/native \
  ode-linux-platform:wave4
```

During parallel development, mount a committed, frozen worktree so compilation
cannot observe partially edited source. After integration, rerun with the final
checkout at the same `/src` path and the same volumes; this reuses dependencies
while validating the final application and inventory. Sanitized case summaries
and captures are in the target volume's `linux-platform-results` directory.
The native credential fixture has its own image/volumes and private D-Bus session;
see [the native fixture](../../../tests/native-credentials/linux-driver.md).

## Native results and limitations

The new independent-stdio/termios scenario passed on the native macOS host,
covering both demo and sign-in exit; the 27 harness unit tests also passed. The
Linux credential fixture was rerun against the unchanged production provider:
all nine native checks passed in 2.090 seconds. Its summaries confirm the locked
existing-key check, removal of the persisted disposable item, and fixture cleanup.

Linux cache priming used committed source `541d8af` in a read-only worktree on
`aarch64`, Linux kernel `7.0.14-linuxkit`, with the memory-bounded profile described
above. Verified OpenTUI bootstrap, the real application build (5m43s), no-desktop
check (1m46s), and all 36 driver unit/safety tests passed (seven ignored). The
owned priming container was then deliberately stopped at terminal discovery so
the coordinator can run the final integrated trust/UI revision and inventory
using the warmed volumes. The interrupted terminal command is not counted as a
passed suite. The final integrated result is recorded below.

The first final-source Linux discovery reused an old harness library after the
read-only checkout changed at the same `/src` path. Cleaning only
`ode-terminal-harness` resolved discovery without changing source. The following
full run against production revision `fbaa02e` passed 35 of 38 applicable cases,
including both new live trust cases. The three native video playback cases
failed because the headless container had no audio device and ALSA diagnostics
corrupted its terminal. An isolated ALSA null PCM probe removed diagnostics but
was unclocked, immediately exhausting the eight-second clip. Both failures are
retained in local logs; neither is counted as a successful run. The clocked
PulseAudio fixture preserves all existing native playback assertions. Its targeted
retry passed all three cases against the unchanged production executable
`ode 0.14.0-alpha.1 (fbaa02e)`, SHA-256
`896fce8b95f5031adc2d8063d01777c0500d641fa19bae80d76249cf68cfd4d2`.
The Rust driver recorded exit 0 and no leftover owned descendants for each case;
the owned container was removed. This proves native decoding, frame advancement,
pause/seek/mute controls, and private-file cleanup with virtual audio, not audible
hardware output.

The complete final Linux run then passed **38/38 applicable terminal cases**
against clean frozen source `7d8763f6ea392c5c2537e660eb9503f664db3ac9`.
The checkout was unchanged and clean after execution. Verified OpenTUI bootstrap,
the actual application build (20.75 seconds), no-desktop check (2.07 seconds), and
all 36 driver unit/safety tests (seven intentionally ignored) also passed. Actual
executable provenance, rather than container Git warnings, was recorded:
`ode 0.14.0-alpha.1 (7d8763f)`, SHA-256
`4f4b7d501e7adce91d8e8adf76bd8944cabb26c6bb212421670f8adde42cc2b4`.
The complete command took 5m05.9s with the same memory-bounded debug profile.

All 38 Rust case proofs report success, exit 0, no deadline/process stop, and zero
leftover descendants requiring driver cleanup. The owned final container was
removed. This includes all native video controls and both live permission/expired
session transitions; no playback assertions were skipped or weakened. Logs,
source/profile metadata, and aggregated case proofs are respectively
`target/wave4-platform-linux-final-pulse.log`,
`target/wave4-platform-linux-final-pulse-host.json`, and
`target/wave4-platform-linux-final-pulse-proofs.json`. Sanitized captures and
original per-case proofs remain in the target volume at
`linux-platform-final-pulse-results`.

The first full-symbol priming attempt made the local Docker VM/control calls
unresponsive during compilation/linking. Only the owned fixture container was
stopped; no VM or unrelated service was restarted. The single-job, symbol-free
retry completed those component checks without the stall. This is a fixture
resource profile change, not a production optimization or a claimed root cause
of the VM behavior.

Local component logs and sanitized credential proof are under
`target/wave4-platform-*`. Earlier 4A results remain in
[the library record](../../architecture/backend-library-boundaries.md); they are not silently
relabeled as final results for later trust/UI changes. Final integrated app,
terminal, media, and headless outcomes are recorded above for Linux; macOS
results are recorded below; remaining platform boundaries stay explicit.

| Surface | Local capability | CI configuration and remaining boundary |
| --- | --- | --- |
| macOS application, PTY, and media | Final integrated native suite passes 40/40 at clean `77c8004`; every case exited 0 with no leftover descendants requiring driver cleanup. | Main unit/build checks and new native terminal job. |
| Linux application, PTY, and media | Final review/gallery app/headless/runner checks and all 39 applicable terminal/media cases pass in the Docker VM at `77c8004`; earlier 38-case Wave 4 checkpoint is retained above. | Existing Linux jobs plus the no-desktop check. Container results are not a physical desktop-session claim. |
| Linux Secret Service | All nine real GNOME Keyring/private D-Bus checks pass, including locked-existing-key and cleanup guards. | Dedicated native credential job. |
| Windows Credential Manager | No Windows host or VM available locally. | Existing native Windows credential job runs on the next push; native outcome remains unverified until execution. |
| Windows application | No local native run claimed. | Existing native unit/build/package jobs plus the new no-desktop check. Cross-compilation does not establish native behavior. |
| Windows terminal driver | Execution deliberately fails closed before spawning. | Native process ownership/descendant cleanup is not implemented for Windows. A Windows PTY smoke job must wait for that support. |

The terminal driver uses creation-identified owned processes on Linux/macOS and
does not treat Windows compilation as proof of Windows process cleanup. No claim
is made that this slice adds Windows terminal execution or replaces the required
native Credential Manager result with a Linux/container result.


## Final integrated review and gallery validation

The 38-case `7d8763f` run above is the historical Wave 4 checkpoint. The subsequent
integrated gallery and review fixes were validated separately against clean,
frozen source `77c80041a4f0ff3477dc6d88e5eb2f78a71a63d9` on the same Linux ARM64
Docker fixture. Verified OpenTUI bootstrap, the actual application build (53.63
seconds), no-desktop check (47.23 seconds), and 36 driver unit/safety tests (seven
intentionally ignored) passed. The full **39/39 applicable terminal scenarios**
passed, including distinct gallery pixels, item keyboard viewers, parent-event
actions, offline cache restoration, all native video controls, and both live trust
transitions. The application includes the focused atomic SDK projection snapshot
patch and gallery event feature; the relevant SDK dependencies were rebuilt.

Actual executable identity was `ode 0.14.0-alpha.1 (77c8004)`, SHA-256
`3baa509876eaa67045c6b2b19f82a0084bbdf29b8d03526d2c41bb75c46714af`.
The Git-worktree warnings from the container build are retained in the raw log;
provenance uses the recorded executable output and hash, rather than assuming an
environment override succeeded. The full command took 6m29.9s, with one Cargo
job, no dev/test DWARF symbols, debug assertions enabled, two CPUs, 6GiB RAM and a
6GiB combined memory/swap cap. Native audio used the private clocked silent sink;
this is not a physical audio hardware result.

All 39 per-case JSON proofs report success, exit 0, no deadline/process stop, and
zero leftover descendants requiring driver cleanup. The owned container was
removed; source remained clean and unchanged before/after execution. Proofs,
metadata, and log are in `target/final-review-gallery-linux-retry-proofs.json`,
`target/final-review-gallery-linux-retry-host.json`, and
`target/final-review-gallery-linux-retry-run.log`; original per-case results and
sanitized captures remain in the dedicated target volume under
`final-review-gallery-linux-retry-results`.

An earlier final-review attempt at `b20c468` was deliberately stopped before
terminal execution so a test-only `#[cfg(test)]` annotation could resolve a strict
Clippy finding. Docker control requests temporarily timed out during that build;
the daemon recovered without restarting the VM or unrelated containers. Bounded
confirmation verified the owned container absent and its client exited 143.
The interrupted source stayed clean and frozen throughout. Its original log,
metadata, and control-call evidence remain under
`target/final-review-gallery-linux-*`; that attempt is not counted as a passed
39-case run.


The coordinator also completed the final native macOS suite against clean
`77c8004` in the separate `ode-final-validation` worktree: **40/40 scenarios
passed**, with driver exit 0. All 40 case JSON proofs report `passed: true`,
`exit_code: 0`, `stop: null`, and `owned_descendants_cleaned: 0`. The macOS-only
native configuration case accounts for its one-case difference from Linux.
Artifacts are in the root checkout's `target/hardening-gallery-terminal-final`.
The coordinator additionally reports the final Tuwunel integration passed in
5.844 seconds. These are native macOS results; neither substitutes for Windows
Credential Manager execution on its configured runner.
