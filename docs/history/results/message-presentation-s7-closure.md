---
kind: implementation-results
status: in-progress
---

# S7 location, gallery and release acceptance

December 12, 2026. Companion to the [audio output record](message-presentation-s7-audio-live.md)
and [implementation plan](../../planning/message-presentation-s7.md).

## Scope and source

Four coordinated lanes covered Mac integration, Windows acceptance, Ubuntu
acceptance and independent source review. Each VM had one GUI operator. Existing
CI remained disabled. No personal account was messaged and no installed host
binary was replaced.

The shared corpus used the pinned Matrix SDK with ephemeral test-only sessions.
The dedicated pair received valid, invalid and unsupported-CRS locations; seven-item
mixed galleries; and deliberately missing/corrupt audio. Both plain and encrypted
rooms contained only these two test accounts. SDK authenticated downloads matched
all six supported gallery-item plaintext hashes. The unknown entry occupies
ordinal five; a second audio and distinct second video follow it. Test video A
uses a moving pattern and 990 Hz; video B is blue with 1540 Hz. All media and
locations are synthetic/public fixtures; microphone recording was not used.

Final application source is the prior integration archive plus the startup-drain
delta and closure delta SHA-256
`80a74d7728e876e7f76c4a6490d776929cf51c98b9aabda48ff038f8380638d5`.
The closure delta adds safe external-launch admission, production source-archive
export and complete nested audio controls in inspector keyboard order. It does
not change helper or decoder bytes. A subsequent modal-scroll delta is
`4862b1a1c6a7606e8890bba13d775d28b17762982e97aeb224247aad3eea686a`.
The final authentication-repair delta is
`c1f4e2523e4002ba65aafe4eade17aec5ad1b1fa37886c10619f21dcd2673a7f`.
It repairs persistent device-key publication before account activation. A final
helper-notice delta is
`523d11f3997afcff15375b2c7c53f019fb11492a6ad3980d852198258a65a4b5`.
This changes helper callback classification and matching packaged source; native
decoder libraries remain unchanged. Exact source manifests, command logs, hashes,
raw output captures and screenshots live under ignored `target/s7-live/closure/`.

## Findings and fixes

- A queued external Open could outlive the account task while waiting for a blocking
  worker. The service now cancels unadmitted work before shutdown/drop. After the
  queue delay, launch revalidates the exact accepted attachment and lifetime before
  admission. Already admitted OS dispatch cannot be recalled; shutdown does not
  wait for it. Durable saved files survive cancellation or launch failure. Held-pool
  tests cover actual service Drop and source/view invalidation without opening an
  external app.
- Optimized installed binaries previously had no production reference to the audio
  source/relink archive. `--export-audio-source PATH` now exports the matching
  checksum-verified embedded archive before reading configuration or opening an
  account. It refuses existing files and symlinks and removes partial output on
  failure. The archive contains matching helper/native sources, static libraries,
  notices and rebuild instructions.
- Inspector Tab order skipped nested audio Play/Expand controls. Both standalone
  audio and gallery audio now register their actual controls in render order with
  stable item keys. Weak handles are replaced on rebuild and visibility/focusability
  guards remain. Actual Tab/Enter/Expand/collapse tests cover standalone and sixth
  gallery audio in wide and narrow layouts, preserving the draft and session.
- The final native narrow-window check found that the modal's scroll admission
  still accepted only immediate body children. Nested controls could receive focus
  while clipped below the viewport. An attached-descendant check now admits those
  controls while excluding footer siblings. The previous guard fails a real Tab
  regression with the focused Play rectangle outside the viewport; the replacement
  passes Play and Expand visibility assertions in all four layout/item cases.

Initial cross-review found no further concrete blockers in these feature fixes.
The subsequent actual logout/re-login native test exposed a separate encryption
recovery blocker: the retained local crypto account still considered its device
keys published after remote logout deleted the server device. The recreated
Windows device existed in `/devices` but was absent from `/keys/query`; old cached
history remained readable while a fresh encrypted event could not decrypt. The
authentication repair republishes only the existing signed identity from the
persistent store, queries the server again to verify it, and rejects conflicts or
incomplete queries before worker activation. It also heals an affected saved
session during Restore. Authenticated session/device metadata is saved before the
network reconciliation so cancellation cannot strand a bound crypto store.

The full application suite now passes 1,263 tests with six ignored; strict Clippy,
the no-default-features check and four exact native PTY cases pass. Windows Restore
changed independently queried server key presence from absent to present, retaining
the same local device. The new encrypted recovery fixture decrypted on Windows,
Mac and Ubuntu. Their native Save paths preserved the known 27-byte hash; binary
content disguised as text was refused for external opening. No crypto store or
key backup was reset. A second actual Windows logout/password re-login also
decrypted a newly sent encrypted fixture, saved its exact bytes and refused unsafe
external opening. Both runs retained device `X7GnEiZGJ0` and the same independently
queried public-key fingerprint. Mac also decrypted that second fresh event.
Independent final source review found no remaining concrete code blocker in the
repair. The subsequent helper callback correction is described below.

Initial findings and unsuccessful native attempts remain in the evidence instead
of being replaced by successful screenshots.

## Native acceptance

Initial received-event runs on all three ARM64 VMs verified canonical location
copy, explicit fixed OpenStreetMap destinations, safe invalid/unsupported location
presentation, exact gallery exports and explicit external opening. Save alone did
not open a viewer. Export bytes survived application exit. Ubuntu additionally
measured each distinct gallery audio/video tone and silence after closing video;
its accepted capture phases are distinguished from exploratory misclicks and
expired captures.

All three native clients then played the same dedicated two-minute encrypted WAV
while the SDK sender edited it. Each accepted the replacement, reset playback and
reaped its helper. A live gallery reorder retired the playing original ordinal;
explicitly playing its new ordinal succeeded. Redacting that parent while playing
removed its controls, closed the player and left zero helpers with no late restart.
Ubuntu measured fresh nonempty sink-output samples before each mutation and zero
RMS afterward. These runs used the v2 artifacts; v3 changes only modal scrolling.

Mac reported an output-device failure on the first post-reorder Play attempt. It
showed a controlled Retry state and left zero helpers; Retry recovered playback,
and redaction was sent only after the new helper was playing. The cause of that
device failure is not established. The failed attempt remains separate from the
accepted redaction proof.

The optimized v4 Mac artifact restored its saved account and played, but at about
17 seconds reported another output-device failure. Retry recovered and Stop reset
to 0:00/helper0. CoreAudio logged an overload at that time. The helper discarded
CPAL's typed callback kind and treated recoverable XRUN, route-change and refused
real-time scheduling notices as fatal. It now counts XRUNs atomically and keeps
those documented nonfatal notices alive; device loss, invalidation and all other
or future error kinds remain fatal. Callback work stays atomic with no formatting,
locking or allocation.

A matched native 400 ms scheduling-stall test killed the old helper at 2.26 seconds.
The new helper recorded one XRUN, continued to 11.434 seconds and stopped cleanly.
A separate natural two-minute clip reached 120,000 ms with no errors and exited
cleanly. The historical spontaneous callback's exact kind was discarded, so its
attribution remains qualified; the controlled overload-handling defect and repair
are directly measured. These checks establish recovery, not glitch-free audio.

The final optimized v5 Mac app repeated real received WAV, MP3 and Opus output
through a Terminal-launched CoreAudio process tap. Nine accepted tone/silence
phases cover pause/resume, switching, seek, mute/unmute and Stop, with the exact
new helper hash and helper1→0 teardown. A second set of thirteen accepted phases
covers real helper crash/Retry, thread, room, account-picker, actual logout and
quit retirement. Each accepted phase contains at least 30,720 received frames;
the five complete recordings report zero capture errors/drops. Earlier empty,
expired or paused/ended exploratory intervals are explicitly excluded. Quit also
removed the exact owned private run directory.

All three clients additionally accepted edit/reorder/redaction while independent
sync traffic continued and an exact uncached encrypted media request was held by
a disposable loopback TLS proxy. Each retired Loading before releasing that
request and left helper0/no automatic reopening. Windows ran these three cases on
v4 before rebuilding v5; no helper was launched and the preparation/controller
source is unchanged. Mac and Ubuntu ran v5. Transport cancellation can prevent a
late response from reaching Ode: these runs are not presented as injected delivered
callbacks. Deterministic stale-completion tests cover that separate path. Ubuntu
recorded real sink silence after releases; Mac's idle tap had zero frames, so no
sampled-silence claim is made for those idle intervals.

All three clients also measured five genuine held-download boundaries: room,
thread, account, actual logout and quit. Windows switched to the other dedicated
identity and back; Mac and Ubuntu exercised the account-picker scene. Test
configuration is restored byte-for-byte, proxies are stopped and temporary TLS
keys are removed on all three VMs.

Windows v5 recordings independently passed mandatory-format output, switching,
helper-crash/explicit-Retry and actual Playing-to-Logout with complete recordings
and zero capture errors/drops. A failed earlier logout recording is retained beside
its clean repeat. Two isolated Seek/Mute attempts showed the intended 440→880→
silence→880→Stop sequence, but their recorder reported one and then three XRUNs
and marked each incomplete. Neither establishes a clean isolated v5 Seek/Mute
recording; no application/helper fault was observed. This measurement remains open.

After every client's final actual logout and retained password/vault re-login, a
new SDK sender device/client made its first room send using a fresh Megolm session.
Independent wire digests confirm it differs from the Loading sender's session.
Fresh server queries found all three native device identities published; the
Windows public-key fingerprint remained unchanged. All three native clients
then automatically decrypted event
`$370DlZGxlHcLB0vX_5VeypQ76MXDGYT5IQk4imAFilo`, filename
`s7-final-lifecycle-guard.txt`. Explicit Save and Open persisted separate 27-byte
files with plaintext SHA-256
`3b722ae6f3b529f25107938cb4deb965a0cb557f2b9ee5b53fa420307315a13e`.
External opening was refused without a viewer. Mac and Windows showed the full
reason; Ubuntu's long footer clipped the suffix, so its screenshot alone does not
establish the exact wording. No crypto store or key backup was reset.

All owned SDK senders/controllers and the diagnostic session logged out cleanly;
none remain running. Mac and Windows finish Connected with empty composers and
zero helpers; Ubuntu's final measured Playing-to-Quit left app0/helper0. Automation
input is released. Synthetic durable exports and failed attempts remain as evidence.

Final Windows and Ubuntu v4 runs verified fresh encrypted receipt and exact guarded
exports; Windows additionally exercised actual logout/password re-login. Wide and
narrow keyboard checks used v3; v4 changes authentication only. Ubuntu measured
thread-reply audio and helper-crash/device-failure recovery. Its brief network test
restored networking but did not visibly observe Connecting, so it establishes no
new offline-cache behavior. Windows exercised both test accounts without purging
local encryption data. See the per-platform evidence and `matrix.json` under
`target/s7-live/closure/` for the exact lineage and qualified observations.

## Final local artifacts

| Artifact | SHA-256 |
| --- | --- |
| macOS ARM64 optimized application | `8aec2ffa74aa19c78db39b836c137a6f0f94d17bf26cca95bce40c8f0ab754db` |
| Windows ARM64 debug application | `190534a4a2797dfd7bb936ab8e470c849040890d409e33fd0c07a506f23ddd2b` |
| Ubuntu ARM64 debug application | `012c40d2e98c8468fde59ad59b1313a12886ef37114189e5eb7f529fd493b8ca` |
| Local Mac release package | `c09d1e56b9c1f6a496d15c8767ad0a590a26954c13375e2e05481cbebe0b4588` |
| Matching Mac helper source/relink archive | `8cf3d0610702436a796369b274bdbe1eee207386b0ee96a7e0e5190f8742b283` |

The package contains the byte-identical optimized application and matching source
archive. An isolated copy and the VM application both exported that archive with
an empty environment; a repeated destination failed with exit 2 without overwrite.
The final application links only system dynamic libraries. Package assembly and
source export pass; no package was published or host-installed binary replaced.

Final local checks: 1,263 application tests passed, six ignored; 14 standalone
helper tests passed, including typed callback and real process/native contracts; strict all-target
Clippy, no-default-features check, pinned formatter check, four exact native PTY
cases and catalog validation (114 event entries, 12 room-message branches) passed.
Unit/PTY proofs and measured VM behavior remain distinct.

## Distribution limits

These VMs measure ARM64 macOS 26.6.2, Windows 11 26H2 and Ubuntu 26.04.1 GNOME.
They do not establish x86_64 packages, KDE, alternate terminals or old macOS.
Internal audio requires macOS 14.2; older-version fallback has source/unit coverage
but has not been run on an older Mac VM. Publishing other architecture packages
requires native package verification on those targets.

Microphone capture/voice-message sending and calls remain separately scoped.

## Strict phase closure

This record establishes the bounded ARM64 implementation and representative native
acceptance evidence, including the corrected Mac overload-handling defect. It does
not close every combination in the original A6 matrix. The overall S7 plan remains in progress:
the current record includes pending-fetch mutations, all five Loading boundaries
on all three VMs, many measured Playing boundaries and fresh-session encrypted
intake after real reauthentication. The isolated Windows Seek/Mute capture quality
gate remains open. Genuine delayed local decoder/probe mutations, the complete
per-platform network/device/crash and layout/draft/read/theme combinations also
remain distinct from the measured subset. An account-picker exit is distinct
from switching identities; a thread-exit proof is distinct from already-playing
thread entry. Complementary deterministic tests do not silently fill native gaps.
Those remaining strict checks must stay explicit before full phase sign-off;
the local release does not imply unmeasured architectures or operating systems.
