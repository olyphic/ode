---
kind: implementation-plan
status: in-progress
---

# S7: audio, static locations and mixed-media galleries

Drafted December 11, 2026. Parent: [message presentation](message-presentation.md).
S0–S6 are accepted; this document scopes S7. Native output evidence is now present
on macOS, Windows and Ubuntu. Inline audio, switching/resume and expanded controls
have live-account evidence; see the [live audio results](../history/results/message-presentation-s7-audio-live.md).
Static locations, guarded exports and gallery integration now have representative
native evidence on all three ARM64 VMs; the local optimized Mac package is assembled.
See the [current acceptance record](../history/results/message-presentation-s7-closure.md):
1,263 application tests, 14 helper tests and four exact native PTY cases pass.
A recoverable Mac overload was incorrectly fatal; the helper fix is measured with
a matched stall and a natural two-minute run. Strict A6 combinations remain open.
See the [A0 execution checkpoint](../history/results/message-presentation-s7-a0.md)
for measured results and remaining gates.
The user requested an independent agent review and live-account VMPal acceptance.
Review status and corrections are recorded at the end of this document.

## Outcome and scope

Received audio and voice notes can be played deliberately inside Ode; static
locations have useful, explicit actions; every supported mixed-gallery item has
its own correct controls. The timeline, threads, inspector, search results and
safe notification summaries describe the same accepted content and capabilities.

| In S7 | Completion behavior |
| --- | --- |
| Legacy `m.room.message` / `m.audio` | Audio descriptor, metadata, Play/Pause, Stop, seek, restart, elapsed/duration, mute, Save and Open externally |
| Voice-note compatibility fields inside `m.audio` | Voice label and bounded supplied waveform/duration; same authenticated player and lifecycle as ordinary audio |
| Legacy `m.room.message` / `m.location`, including enabled typed MSC3488 fallback fields | Validated static coordinates, description, optional altitude/uncertainty, Copy coordinates/geo URI and Open in OpenStreetMap |
| Received `dm.filament.gallery` | Per-item image, audio, video and file controls, including entries beyond the four inline previews; original parent-event semantics preserved |
| Unsupported, invalid, redacted and undecryptable cases | Existing truthful S4 policies, no invented media action or raw-payload dump |

S7 does not add recording, audio/voice sending, transcription, playback speed,
playlists, background media sessions, map tiles/geocoding, GPS permissions, live
locations, gallery composition, calls, polls or pinned-message UI. Uploading an
ordinary file keeps its existing behavior; it does not imply voice-note creation.
Top-level extensible events remain governed by the existing disposition catalog;
compatibility data inside a supported legacy event is not a claim of full
extensible-event support. Animation/custom-image emoji remain separate follow-ups.

Audit mapping: P06, C07, C09, C11; fixture group F and affected surface group H.
Retain S4 invalid-content policy and S5 spoiler policy, especially for captions,
filenames, previews, Copy and notifications. Do not reinterpret the historical
[audit](../history/audits/matrix-rendering-audit.md) as a current implementation inventory.

## Source baseline and constraints at planning time

- [Model](../../src/backend/model.rs): `GalleryItem` carries image descriptors and
  metadata only. Parent image targets already support an optional item ordinal.
- [Media projection](../../src/backend/media.rs): audio/video/file gallery entries
  still direct users to another client. Existing image queues, caches and stale
  completion handling are reusable patterns, not an audio implementation.
- [Video loading](../../src/backend/video.rs) owns authenticated fetch/decryption,
  bounded preparation and leased private files. Its limits are video-specific.
- [Video UI](../../src/frontend/video_ui.rs) and
  [viewer](../../src/frontend/video_viewer.rs) provide modal/focus/ownership patterns;
  current video identities lack a gallery ordinal.
- [Downloads](../../src/backend/runtime.rs) currently resolve a top-level attachment
  and automatically open the saved file. Gallery Save and Open must be distinct.
- [Private workspaces](../../src/backend/video_temp.rs) already have leases,
  random names and bounded recovery. Their suffix allowlist is video-specific;
  audio must be recognized by cleanup. Windows protection must be measured rather
  than described as equivalent to Unix mode bits.
- Pinned Matrix SDK 0.19.1 / Ruma events 0.35.1 expose typed audio/voice compatibility
  fields and static-location accessors. Freeze actual enabled features and raw
  fixtures at the implementation checkpoint; a published spec alone is not proof
  that this dependency resolution accepts every field.
- The SDK's media API buffers a complete response. Metadata admission and checking
  bytes after download are **not** a streaming HTTP or peak-allocation guarantee.
- Existing OpenTUI Audio is a full-decode sound-effects pool without the required
  seek/position/unload contract. Its native video path is H.264/AAC MP4/MOV and
  requires a video stream. Neither is a valid shortcut to Ogg/Opus voice playback.

The working tree currently includes completed, uncommitted theme and macOS
notification-permission work. Preserve it. Before implementation, record the full
source manifest and establish a reviewed integration checkpoint; never start lanes
from unrelated moving copies or stage unrelated user work indiscriminately.

## A0: settle the audio dependency and packaging gate first

The planned default is one packaged `ode-audio` helper containing decoding **and**
output. It uses a pinned minimal FFmpeg decoder configuration and CPAL output.
A separate process isolates blocking decoder/device operations, permits hard
teardown, and avoids changing OpenTUI's native ABI or loading two incompatible
FFmpeg builds into the main application's address space.

This is a design choice awaiting the following executable feasibility gate:

1. Build a minimal helper for Mac ARM64, Windows ARM64 MSVC and Ubuntu ARM64.
   Start from the existing native FFmpeg source/build provenance, but explicitly
   enable and prove Ogg/Opus, WAV/PCM and MP3 demux/decoding and required resampling.
   Existing video artifacts do not prove these codecs. CPAL 0.18.2 is a researched
   candidate; resolve and pin compatible exact versions/features at this gate.
2. Prove explicit play, sample-backed elapsed position, pause, seek and teardown
   with local generated tone fixtures on each VM's output device. Verify no
   microphone capture or input-device permission is needed.
3. Exercise blocked open/decode/device-stop fixtures. Cooperative stop is bounded;
   the supervisor can terminate and reap its exact owned process within two
   seconds. A process can be replaced; an unkillable Rust thread is not a fallback.
4. Produce the helper with native setup/release preparation, then consume its
   target-specific verified artifact from the app build. No recursive Cargo build
   from `build.rs`, runtime compiler, arbitrary PATH `ffmpeg`, first-play download,
   or silent external-player substitution. Missing build assets fail with an
   actionable setup command. Existing documented source-build/install commands
   must continue to work after the explicit native setup step.
5. Record source revision, enabled codec/configuration flags, target, hashes,
   macOS signing, Windows no-console launch, shared-library resolution and all
   corresponding license/source/distribution notices. Extend the native installer
   and its tests rather than introducing a competing artifact inventory.
6. Native architecture/package builds for existing advertised x86_64 targets are
   also required before publishing packages. ARM64 VM tests cannot establish them.

If the helper cannot meet these gates, revise and independently review this
architecture before dependent UI work. Do not quietly reduce S7 to external-only
playback. Rodio/Symphonia without a separately proven Opus decoder is insufficient;
no SDK/OpenTUI upgrade is assumed or authorized merely to avoid this gate.

## User interactions

### Audio and voice

- A compact card shows Audio or Voice message, safe filename/caption, known
  duration and a Play action. Nothing fetches audio or opens a device on receipt,
  selection, inspecting metadata, rendering, notification or waveform display.
- Play opens the player and begins only this explicitly requested track when
  loading succeeds. Opening an inspector or details page alone stays idle.
- The player has visible Play/Pause, Stop, Back/Forward 10 seconds, Restart, Mute,
  Save, Open externally and Close controls. Show elapsed time and known duration;
  use “unknown duration” where appropriate, not an invented zero or completion.
- States: idle, loading, ready/paused, playing, seeking, ended, failed and retired.
  Play after ended restarts. Unknown/unseekable streams expose a truthful reason
  rather than pretending to seek. Errors offer explicit Retry/Save/external actions
  when still valid; missing devices never masquerade as successful playback.
- Supplied voice waveforms are optional, bounded and informational in S7. Do not
  decode an entire track to manufacture one or add waveform-click seeking yet.
- One active audio/video playback session per Ode process. Starting either stops
  the other before the new session is admitted. Repeated Play coalesces or replaces
  a pending request; it never creates a playlist or layered sound.
- Closing/hiding the player, changing room/thread/account, logout, source edit,
  redaction, removal and app shutdown stop playback and retire its generation.
  Ordinary OS focus loss does not stop a deliberately playing visible session.
  Playback never resumes automatically after a transition or device recovery.

### Static locations

- Show a Location label, spoiler-safe description and validated coordinates.
  Render optional altitude and uncertainty honestly; unknown accuracy is not zero.
- Explicit actions are Copy coordinates, Copy geo URI and Open in OpenStreetMap.
  Build a fixed HTTPS map URL from validated numbers only. The named action makes
  the external destination clear; do not forward sender-controlled URLs or labels.
- Rendering, inspecting and notifications perform no map, tile, reverse-geocode or
  GPS requests. Generic rich-text links retain their HTTP(S)-only scheme policy.
- Invalid/unsupported coordinates retain a safe description and explanation with
  no open/copy-coordinate action. Do not expose raw invalid payloads as a URL.

### Mixed galleries

- Preserve received order and original item ordinals, including unsupported gaps.
  Keep at most four inline previews; the full ordered attachment list is available
  in the existing wide inspector and narrow details dialog.
- Images retain existing View behavior. Video/audio items have their own Play,
  Save and Save and open externally actions. Files always have Save; external
  opening is available only for the validated types described below.
- Compatibility decision: change existing top-level Download to Save-only too,
  preserving its action ID and keys while updating its visible label and help.
  Add the distinct Save and open externally action to standalone attachments and
  gallery items. Test that Save never launches an OS association, including the
  existing top-level download completion path.
- An explicit external-file action exports only that item durably, names the
  action clearly, and dispatches to the OS association without shell interpolation.
  OS associations can execute programs: executable, script, shortcut and unknown
  types are Save-only. External opening is restricted to validated supported media
  and an explicit document allowlist frozen and reviewed in A1. Validate content,
  declared type and final export suffix together; sender MIME or filename alone
  cannot grant eligibility. A renamed or ambiguous export falls back to Save-only.
  Include disguised MIME/filename and executable-association fixtures. This is a
  type restriction, not a claim that external viewers sandbox received content.
  Starting an external media player
  first stops Ode's internal session; external application lifetime is outside
  Ode's playback guarantees and is explained in the action description.
- Parent Reply/React/Thread/Readers/reactions still target the real Matrix event.
  Ordinals are attachment positions, never invented child event IDs.
- At least two independently playable items of the same kind must work; no button,
  request slot or completion can silently select the first item instead.

## Frozen contracts and ownership

Before lanes start, the coordinator lands a small shared contract and fixture
registry. Names below are intended interfaces; implementations can use existing
project naming conventions while preserving these semantics.

| Contract | Required contents/invariants |
| --- | --- |
| `AudioAttachment` | Full plain/encrypted `MediaSource`, safe filename/caption, optional MIME/size/duration, typed voice flag and bounded waveform. Debug output redacts source/key material |
| `LocationAttachment` | Parsed WGS84 numbers and canonical geo URI, safe description, optional altitude/uncertainty; validity/unsupported disposition distinct from absence |
| Item descriptor | Extend `GalleryItem` with typed audio/video/file data; retain images. One authoritative descriptor/capability path; no label/extension-based routing |
| Attachment target | Account/session owner, view room/thread, parent event or supported transaction identity, optional original ordinal, expected full descriptor/fingerprint |
| Operation token | Request ID and owner generation carried through admission, download/probe, player, seek, Save/external and every completion |
| Playback session | At most one active audio/video owner, backend-private file lease and child handle. No client/vault ownership in widget callbacks or IPC |
| Actions/events | Typed load/play/control/stop/save/open requests and correlated results; named keyboard actions and generated discovery/Help metadata |

Re-resolve current accepted content under the existing selection/store admission
rules before work is queued. Validate account, full view/thread scope, parent,
ordinal and descriptor. Revalidate on completion and immediately before opening
an external program or saving. Reject replacement, reordering, redaction, detached
inspector, room/account switches and local-echo changes. Never keep a store/UI lock
across network, file dialogs, decoder/device operations or process waits.

A retained inspector may act on its own explicitly inspected message even when
another message is selected, while that same room/thread and accepted descriptor
remain valid. It must not be rebound to the currently selected card by accident.
Missing/redacted/undecryptable content does not gain actions from an old snapshot.

### Projection rules

- Use the pinned typed Ruma audio and location accessors, including compatibility
  precedence, rather than scanning plain bodies or raw JSON to infer media.
- Preserve filename versus caption and accepted rich/spoiler representations.
  Standard audio duration is the initial display value, then compatibility duration
  if absent; decoder duration is authoritative after probing. Conflicts never set
  trusted allocation sizes or drive a fabricated progress clock.
- Bound waveform projection to 256 visible bins and inspect at most 4,096 supplied
  samples; normalize only validated typed amplitudes. Typed deserialization may
  already have allocated larger metadata, so this is a retained/UI work bound.
- Parse bounded `geo:` URIs (maximum 2 KiB) with RFC 5870 WGS84 decimal latitude
  [-90,90], longitude [-180,180], optional finite altitude, and one nonnegative
  uncertainty parameter. Accept absent CRS or explicit WGS84. Reject controls,
  query/fragment, non-finite/exponent numbers, duplicates and malformed reserved
  parameters. Unknown CRS gets an unsupported disposition. Syntactically valid
  optional extension parameters are bounded and never forwarded to the map URL;
  freeze their exact acceptance/canonicalization tests in the contract.
- A malformed known event/item follows existing S4 invalid-content behavior.
  Do not add an alternative permissive protocol parser to salvage selected fields.
- Audio/voice/location summaries must work in threads, reply previews, loaded
  search and notifications without autoplay or extra network work. Concealed
  spoilers stay concealed; location coordinates and encrypted media descriptors
  do not appear in notification previews or routine diagnostics.

### Resource and process limits

Initial values are concrete defaults to validate, not performance claims:

| Resource | Initial budget |
| --- | --- |
| Audio encoded input | 32 MiB; metadata admission plus post-fetch byte check |
| Audio fetches | One active, four pending, 120-second total deadline |
| Prepared audio cache | Two files / 64 MiB per account; active leases counted and never evicted while in use |
| Track duration | 30 minutes maximum after probing; unknown duration uses bounded incremental decoding |
| Decoded PCM | Fixed 48 kHz stereo float32; at most two seconds queued (96,000 frames / 768,000 bytes), independent of compressed size |
| Helper IPC | Typed control frames at most 16 KiB; PCM remains inside helper; bounded control queue, coalesced seek/state updates |
| UI progress | At most four updates per second, based on samples actually consumed by output, excluding queued/silence-on-underflow samples |
| Open/probe/device startup | Ten seconds, then terminate/reap and display failure |
| Stop/retirement | Cooperative stop followed by exact-handle kill/reap within two seconds; failure leaves an explicit fault and cannot admit a second sounding owner |
| Retained location/waveform metadata | Bounded as above; no extra persistent coordinate or decoded-PCM cache |

Decode and output callbacks run outside the UI and authenticated SDK threads.
Device callbacks only consume bounded PCM, fill silence and update counters; no
blocking locks, heap allocation, SDK calls or filesystem access. Underflow is
buffering, device failure is failure, and neither advances media position as if
content had been heard. Validate channels/rates/container data at admission and
before application-controlled allocations; unknown duration cannot bypass the
duration/decoded-work ceiling. The PCM ring budget is not a total helper-memory
bound: demuxers, codecs and resamplers allocate intermediate storage internally.
A0 must freeze accepted input channel/rate limits, maximum decoded-frame and
resampler work/storage, and native allocation limits where supported. Test hostile
headers/frames against those limits and measure helper peak memory. Document any
remaining native allocation exposure and containment before accepting A0; do not
claim that checking metadata before decode bounds all FFmpeg allocations.

The helper receives only an owned private input and opaque generation, never MXC
URLs, tokens, encrypted-file keys or account settings. Disable FFmpeg network and
nested external-resource protocols: no HLS/playlist/URL fetch or arbitrary relative
file inclusion from a received attachment. Allowlist actual demuxers/codecs.

Use the private workspace/lease model for plaintext decoder inputs. Extend its
format/suffix cleanup safely; verify Windows ACLs or reject unsafe preparation.
The parent retains file/workspace ownership until the child is reaped. A child
must also hold a lease recognized by the janitor through its full lifetime; prove
parent-crash behavior instead of assuming a PID marker protects a live decoder.
Use an explicit inherited-handle allowlist where needed, not inherited SDK or
credential descriptors. Parent death/IPC EOF must silence and terminate the helper
within two seconds; use Windows job/creation-identified handles and the project's
owned Unix process cleanup/EOF watchdog contract. Reclaim only positively owned,
unlocked abandoned workspaces with bounded enumeration, never a global temp sweep.

Save is a deliberate user-owned durable export outside the ephemeral-cache budget.
Apply existing download filename/path/overwrite protections, account ownership and
stale-result checks. Save and open externally first completes the same durable
export, then opens the eligible final path. The action makes persistence clear;
report its saved location even if launching fails. Launcher return does not prove
viewer completion: never infer viewer lifetime or delete an export with the cache
janitor. Verify export survives Ode exit and delayed viewer reads. A1 must freeze
export size/queue limits independently of internal playback limits, retaining
existing supported downloads rather than imposing the 32 MiB audio playback cap.

## Execution slices and team

Use one coordinator and three lanes, all from the same reviewed checkpoint.
The names describe ownership, not existing branches to reuse blindly.

| Lane | Exclusive files/work |
| --- | --- |
| Backend/player | New backend audio/location/helper modules, extraction/admission services and temporary-file ownership; helper package/native decoder bridge. Router changes requested through coordinator |
| Frontend | Audio player, location cards, gallery item controls, details parity and frontend/widget tests. Own `ui.rs`, `message_details_ui.rs`, command/keyboard integration once coordinator transfers them |
| Fixtures/native evidence | New received-event/PTY scenarios, fixture media and live-room corpus tooling; no production edits or real-account secrets in fixtures |
| Coordinator | Shared model/router/module declarations, Cargo/lock/native artifact manifests, keyboard catalog contract, shared harness registry, docs, integration and final acceptance |

The shared descriptor/action contract is frozen for integration. With the user's
authorization to begin, backend and frontend worked against synthetic descriptors
before native output proof. Native audio output is
now verified on all three VMs; representative location/gallery/export and local
packaging checks are recorded. Full A6/A7 sign-off remains open, including the
remaining per-platform recovery and interaction combinations.
No two lanes edit shared files concurrently; ownership transfers are explicit.
One heavy build/test/Clippy lane per machine; serialize GUI operators and VMPal
file transfers during interactive acceptance. Existing CI is disabled for cost;
all checks here are local/native unless the user later re-enables it.

| Slice | Deliverable | Exit gate |
| --- | --- | --- |
| A0 | Codec/device/helper/package feasibility and exact dependency decision | Mandatory audio formats play/seek/stop with real output proof on all three VMs; bounded helper teardown; source-build and artifact plan proven |
| A1 | Frozen descriptors, targets, action/event interfaces and raw fixture inventory | Typed/plain/encrypted/voice/location/gallery projections; snapshot equality and capability tests; catalog disposition changes reviewed |
| A2 | Bounded authenticated audio preparation and helper supervisor | Queues, cancellation, errors, stale results, private files, seek generations, crash/device cleanup and video arbitration tested |
| A3 | Audio/voice player and Help/actions | Keyboard/pointer/narrow UI, supplied waveform, all states, no autoplay, draft/focus/read-admission proofs |
| A4 | Static-location projection/card/actions | Parser and map URL tests; no automatic external requests; copy/spoiler/unavailable cases and received PTY proof |
| A5 | Typed per-item gallery playback/save/open | Every item reachable; image/video regressions; two same-kind items; index/descriptor race and parent-event proofs |
| A6 | Integrated real-server and VMPal live-account matrix | Exact final artifacts, authenticated media, audible output, failures/teardown, screenshots/recordings and restored VM settings |
| A7 | Documentation, packaging and independent closure review | All checks pass, support table measured, limits recorded, Mac release ready, parent plan updated only for proved gates |

Integrate in dependency order: A0 → A1 → A2 → A3; A4 can proceed after A1; A5 needs
both audio and existing video adapters validated. Integrate fixture proofs alongside
each slice, then A6/A7. Preserve intermediate failures and identify fixed source
versions. Review the shared contract, helper/process ownership, and final merged
behavior independently before declaring S7 done.

Integration decisions: durable exports have one active request, four queued
requests, a 120-second fetch timeout and a 256 MiB input limit. The SDK currently
returns a whole buffer, so the post-fetch limit is not a streaming allocation
bound. Save never launches an application; Open additionally checks the actual
content, final suffix and declared media type. The compact audio UI uses supplied
waveform metadata, actual playback progress and secondary file controls; narrow
and wide terminal screenshots remain required visual checks.

After reviewing the inline experiment, the user selected inline playback as the
default, with an optional expanded player. Play/Pause, waveform progress and
elapsed/duration stay in the message card. Both views share one session. Expanding
and collapsing must preserve playback and ownership; ordinary rendering must not
fetch or start media. View/account changes and accepted attachment invalidation
still retire playback. Wide/narrow message-context previews were reviewed; this
presentation decision does not replace native playback acceptance.
The inline prototype is implemented and independently reviewed. Thirteen focused
interaction tests cover real keyboard activation, shared ownership, idle expansion,
collapse, nonzero scroll preservation, original gallery ordinals and invalidation.
Light/Dark/Auto message-context previews are under `target/s7-inline-snapshots`.
Strict all-target Clippy passes. A conservative limitation remains: if a history
window evicts the active event from the frontend snapshot, playback retires rather
than trusting an attachment whose current state is unavailable. Ordinary scrolling
and rendering while the event remains retained preserve the session.
Before pause-and-remember, the integrated local suite passed: 1,241 tests passed, six ignored, zero failures
(`target/s7-inline-full-tests.log`). Generated Lua editor metadata was refreshed
and its packaged-metadata test passes. These checks do not close A6 native gates.

The user also selected pause-and-remember when switching audio clips. Keep a bounded
per-account, in-memory position history keyed by conversation, event, original
gallery ordinal and exact accepted attachment. Switching clips safely retires the
old helper; returning starts a new owner and seeks before playing. Completed clips
restart at zero, and finishing one clip never resumes another automatically. Edits,
redactions, hidden spoilers and account changes invalidate remembered positions.
This adds no persistent playback-history store.
The policy is implemented with a 32-clip memory bound. Source-ready independent
reviews found no blockers; 18 focused frontend and 13 focused backend tests pass.
Final local verification: 1,251 tests passed, six ignored, zero failures; strict
all-target Clippy and the current debug build pass. Logs are
`target/s7-live/integration/final-{tests,clippy,build}.log`. Native received-audio
playback and remembered-position acceptance passed on macOS, Windows and Ubuntu;
see the [live results](../history/results/message-presentation-s7-audio-live.md).
These checks do not declare the broader S7 phase complete.

## Automated validation

Reuse existing checks; add behavior proofs rather than duplicating implementation:

1. Model/parser fixtures: ordinary/voice audio, absent/conflicting metadata, plain
   and encrypted sources, filename/caption/spoiler combinations, empty/malformed
   location, valid boundaries/altitude/uncertainty/CRS, mixed/unknown galleries.
2. Admission/lifecycle tests: wrong account/room/thread, same event with replaced
   media, gallery reorder, source edit/redaction/removal while fetching/probing/
   seeking, two reversed completions, full queue, cancellation and local-echo rules.
   Extend `backend/message_surfaces_tests.rs` before service enqueue.
3. Helper/process tests: deterministic tones, PCM/output counters, pause/seek/end,
   underflow, corrupt/truncated/oversized inputs, unknown/false duration, forbidden
   nested resources, no device, helper crash, blocked native call, parent crash,
   bounded child cleanup and private-file reclamation. Do not play test sounds
   through the developer's personal output device.
4. Widget tests: wide/narrow/short resize, all controls by pointer/keyboard,
   Space/seek/mute scoped to player rather than composer/global navigation,
   command palette/Help, nested Escape, selected text, retained inspector,
   literal input, loaded search, theme changes, drafts and read-admission parity.
5. Register exact received-event PTY cases under new audio/location targets and
   extend `message_surfaces`/`galleries`; include non-image items after index four
   and a large gallery. Retain the twelve visible-image/four-inline-preview bounds
   and avoid creating one unbounded native widget per attachment.
6. Run the existing inventory for affected image/video/context behaviors, full
   workspace tests, strict Clippy, pinned formatting, no-default-features build,
   catalog/disposition checks, native artifact verification and disposable Tuwunel
   encrypted-media flows. Record prebuilt app hash per PTY invocation. A zero-case
   or ignored-only run is not a pass.

The terminal driver currently fails closed for Windows child-process execution.
Do not claim its `platform: all` inventory has run there. Keep supported Unix PTY
proofs and Windows VMPal/native tests separate; expanding the Windows driver is a
separate prerequisite if it becomes necessary, not an implied S7 deliverable.

## Live-account VMPal acceptance

### Inventory and accounts

Read-only inventory on December 11: Windows VM 1 and Ubuntu VM 2 were stopped;
macOS VM 3 was suspended. Do not start them merely to draft this plan. At A0/A6,
start/resume the named VMs and preflight tools, network, output device, host terminal
and OS unlock. Never request passwords in chat; use VMPal's saved-password flow or
user-entered unlock if needed. Do not reset existing OS permissions as a shortcut.

Use the dedicated test pair already provisioned on `matrix.example.org`:
`@ode-test:matrix.example.org` and `@ode-peer:matrix.example.org`. Verify their current sessions and
ownership before reuse; credentials stay in private storage outside the repo.
Create additional dedicated test accounts only if cross-account isolation needs
it, as already authorized. Do not use or message the user's personal account.

Use an encrypted S7 test room and an unencrypted counterpart containing only test
accounts. Reuse verified test rooms where suitable, or create clearly named S7
rooms. A test-only corpus sender using the SDK must emit real encrypted events and
uploads for the encrypted case; do not handcraft ciphertext or assume curl can
send E2EE media. Ordinary upload helpers may create audio fixtures, but raw typed
voice/gallery/location events may require this dedicated sender. Never broaden
production sending scope just to manufacture test messages.

The fixtures contain generated tones, synthetic captions and a public landmark
coordinate; no personal audio or location. Retain event IDs, room ownership,
plaintext fixture hashes and source/artifact identity in private ignored evidence.
Record the actual sender client/SDK and returned decrypted event shape. Additional
Element/Element X interoperability samples are useful, but do not require the user
to operate a client for every test.

### Required matrix

Execute against the exact final source/artifact on:

| VM | Native surface and output proof |
| --- | --- |
| Mac ARM64 | Apple Terminal, native output device; available CoreAudio/loopback capture of the helper's real output, or explicit observed audible confirmation |
| Windows ARM64 | Windows Terminal, native default output; WASAPI loopback or equivalent guest output capture |
| Ubuntu ARM64 GNOME | Ptyxis on this VM, native PipeWire/PulseAudio output and sink-monitor capture |

Discover actual capture/tool support at A0. VMPal screenshot tools do not establish
sound recording capability. Do not silently install a loopback driver, change
system audio routing, or call a decoder/null-sink trace proof of audible default
output. If a platform cannot provide capture, arrange an observed audible check
or leave its output gate blocked. Screenshots and advancing timers alone never
close this gate. Restore any deliberately changed VM volume/output settings.
KDE/other terminals are not claimed from GNOME evidence.

For each platform:

1. Receive plain and encrypted ordinary audio, Ogg/Opus voice, WAV/PCM and MP3;
   inspect safely, Play explicitly, confirm output, pause/resume/seek/restart/mute,
   end and retry. Prove silence on receipt and when paused/stopped/closed.
2. Receive a gallery with image, file, audio, video, unknown item and another audio/
   video beyond item four. Reach every supported item by keyboard and pointer;
   verify distinct tones/content and saved-file hash. Parent reply targets parent.
3. Play a track, then start another audio item and a video; only the newest valid
   session sounds. Edit/reorder/redact the source while fetching and while playing;
   no late reply can reopen or resume retired content.
4. Switch room/thread/account, log out and quit while loading/playing. Demonstrate
   stopped output, reaped helper, released file lease and bounded cleanup. Include
   a fixture helper crash and account/session replacement without token leakage.
5. Disconnect/reconnect network; retry known and missing media, test controlled
   corrupt/unsupported audio and missing-device behavior. Test existing cache
   behavior honestly: S7 promises no new plaintext persistent offline-audio cache.
6. Receive valid/invalid static locations. Copy canonical values and open the named
   map action only explicitly. Observe destination coordinates and no map request
   during rendering; synthetic public coordinates may be sent to that provider.
7. Repeat key actions in narrow layout, with existing unsent normal/reply/edit
   drafts, within threads and from a retained inspector. Preserve draft text,
   return focus and ordinary read-admission rules.
8. Capture readable Auto and Light/Dark screenshots of cards, player, failures,
   full mixed gallery and location actions. Record short audio/video evidence of
   actual output and silence transitions, with test labels and credentials hidden.

### Evidence and cleanup

Maintain a machine-readable matrix under ignored `target/s7-live/` containing
source manifest, per-platform binary/helper hashes, OS/terminal/audio backend,
codec/container fixture, event/account/room identity, scenario outcome, output
capture reference, screenshot reference and teardown result. Redact secrets,
media keys, private paths and unnecessary coordinates from shared reports.

Keep failed and superseded runs separate. If a fix changes playback code or helper
bytes, rerun affected native cases on the new artifacts; earlier screenshots are
not evidence for later bytes. Restore VM settings, release automation input,
remove only owned generated exports/processes/temp files, and leave test accounts
usable. Retain a compact committed result record without credentials or binary
recordings; publish support claims only for the measured matrix.

## Definition of done

S7 closes only when all three feature slices and mandatory audio formats work,
all final native gates have evidence, source/build/packaging checks pass, and an
independent review has no unresolved blocking findings. Unsupported codecs retain
truthful fallback and the support table states exactly what was tested. The Mac
optimized release is rebuilt in the main worktree for installation; do not replace
the user's installed binary without a request.

Update the interface/Lua/Help documentation, audit disposition mapping, event
catalog, result record and parent plan together. Keep calls/S8 and other deferred
rendering work explicit; completing S7 must not be described as supporting every
possible Matrix event or every audio format.

## References and review

- [Matrix client-server message types](https://spec.matrix.org/latest/client-server-api/#mroommessage-msgtypes).
- [Voice-message compatibility proposal](https://github.com/matrix-org/matrix-spec-proposals/blob/main/proposals/3245-voice-messages.md);
  actual accepted shape is bounded by the pinned Ruma fields and enabled features.
- [RFC 5870 geo URIs](https://www.rfc-editor.org/rfc/rfc5870.html).
- [CPAL 0.18.2](https://docs.rs/cpal/0.18.2/cpal/) and
  [Symphonia codec support](https://docs.rs/symphonia/0.6.1/symphonia/).
- Existing [progressive disclosure](progressive-disclosure.md),
  [gallery history](../history/results/gallery-rendering-followup.md) and
  [test-driver boundaries](../../tests/test-driver/README.md).

Independent review accepted December 11, 2026 by `independent_plan_review` after
revision and re-review, with no unresolved blocking planning findings. Corrections:

- Durable exports replace temporary external-viewer inputs; launcher lifetime is
  not used to infer viewer lifetime.
- Save-only compatibility is explicit across standalone/gallery attachments;
  external opening has validated type restrictions and disguised-file tests.
- PCM ring limits are distinguished from native decoder allocations; exact
  input/frame/resampler limits and remaining exposure must pass A0.

A0 feasibility and A1 contract decisions were unexecuted at plan review. No
implementation, live messages, VM start or native acceptance run was performed
while drafting and reviewing the plan. The user subsequently authorized execution;
the implementation and live audio evidence are recorded above. Earlier review
approval does not imply completion of the remaining native/package gates.
