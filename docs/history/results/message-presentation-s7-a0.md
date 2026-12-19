---
kind: implementation-results
status: partial
---

# S7 audio feasibility checkpoint

December 11–12, 2026 (UTC). Implements the initial gate in the independently reviewed
[S7 plan](../../planning/message-presentation-s7.md). At this checkpoint A0 remained
open, and audio, location and gallery actions had not yet been connected to Matrix
messages or the UI. No live-account messages were sent during this checkpoint.
Subsequent [live audio results](message-presentation-s7-audio-live.md) record the
integrated UI, encrypted messages and now-proven Mac output; this checkpoint is
retained as historical evidence.

## Implemented

`tools/ode-audio` isolates FFmpeg decoding and CPAL output in one separately owned
process. Ogg/Opus, WAV/PCM and MP3 share bounded decoding, sample-backed progress,
pause, seek, mute, end/restart, shared leases and stdin-EOF retirement. Input is
an owned local file; no Matrix credentials, media URLs or keys cross the protocol.
The native frame, rate, channel, packet, duration and allocation limits are
explicit. Native allocation limits are per allocation, not an aggregate memory cap.

The existing setup tool prepares a separate pinned FFmpeg prefix and a verified
target-specific release helper with matching rebuild/relink sources. Application
builds verify complete source inventories, native provenance and all artifact
hashes, then consume those bytes without downloading or recursively building.
An application test extracts and starts the embedded helper with `--version` and
no audio device. Optimized installed-binary retention/runtime extraction remains
part of A2/A7; unused A0 constants alone do not establish it.

Internal audio requires macOS 14.2 because of CPAL. Ode's existing macOS floor
has not changed. A2 must expose a truthful unavailable state on older macOS before
fetching media; current macOS 26 tests do not establish older-system behavior.

## Evidence so far

| Check | Observed result |
| --- | --- |
| Workspace | 1,331 passed, zero failed, 87 ignored; ignored cases are not native acceptance |
| Helper | 13 native tests on Mac/Nix; eight portable native tests on Windows. Real Opus unknown/dishonest duration work limits and checked timestamp overflow pass on both; blocked-input lifecycle tests are Unix-only |
| Native setup | 29 tests, strict Clippy, portable source-bundle reconstruction and unpacked helper rebuild passed |
| Application artifact consumption | Source-omission/new-source rejection and native embedded-helper startup passed |
| Ubuntu ARM64 | Final prepared helper decoded all formats; 11 control/lifecycle cases and ten hostile/metadata probes passed; output-monitor capture proved 440→880 Hz seek, pause/mute/stop silence and 440 Hz restart for WAV/Opus/MP3 |
| Mac ARM64 | Final prepared helper passed the 11 control/lifecycle cases and ten decoder memory cases; output capture remains unproven while the VM is locked and capture consent is pending |
| Windows ARM64 MSVC | Native linking and non-elevated setup passed; eight probe tests include real exact-child kill/reap. Final WAV/Opus/MP3 captures pass all control/tone/silence phases with zero armed capture errors and a declared 100 ms capture-ring request. Earlier failed runs remain recorded |
| Nix | Native Mac helper built offline and passed 13 tests; all four helper/application derivations evaluate. Eight signing fixtures and independent Apple CLI checks pass; normal Cargo application consumption of the Nix artifact passes |

Measured decoder-probe peaks were about 8.4 MiB on the Mac VM and 25.0 MiB on
Ubuntu for the named ten-case corpus. Playback/control helper peaks were about
18.4–19.5 MiB on Mac and 23.5–25.6 MiB on Ubuntu. These are measured per-process peaks for those fixtures,
not hard memory limits or a Windows measurement.

Final helper hashes associated with the current native evidence:

- Mac: `69c6a57b6009023c7fbaba7ed30a857f523d70932d3273e533ae5516d3707dc0`.
- Ubuntu: `d69b275512635e75189d916eaf4ccc1d375fc4784e15c6cd30dbd3cf616c6168`.
- Windows: `c3654c3d52a8a8e7890f1253bfe3e865f16fa5f1ccf2f284d75dfec5c64c1538`.

Machine-readable reports, source manifests, logs and raw test-only captures live
under ignored `target/s7-live/` and the owned VM test directories. Failed,
superseded and final runs are kept separate. Screenshots do not prove sound.

## Review corrections and remaining gates

Independent reviews caught and corrected timestamp overflow, incomplete source
inventories, unbounded probe teardown, Windows CRT assumptions, installer elevation
heuristics, AppleDouble pollution and relink-input snapshot races. Tests now use
real Opus packets with unknown and lying durations, rather than mocked metadata.

Windows armed capture errors remain failures. Timed instrumentation distinguishes
one undefined first-packet capture flag before the fixture starts: Windows warms
up, requires an actual packet, and retains at most one capture XRUN before both
the first packet and arming. Every other startup or armed fault still fails.
Earlier armed continuity warnings were retained as failed runs. Clean final
Windows captures now exist for all three formats with the optimized probe and 100 ms input-ring
request; intermittent earlier VM capture XRUNs are not erased or called passes.
This test-only request does not change the player's output-device configuration.
The Mac
test needs the VM unlocked and native system-audio capture consent through its
responsible launcher. No password is saved in VMPal for that VM.

Workspace strict Clippy, formatting, no-default-features checking, and current
application artifact tests pass. Nix signing uses a build-only adapter with
credential-free ad-hoc signing and Apple's public strict verification API; no
global Nix policy or signing check was bypassed. The full Nix application package
and foreign native architectures remain untested. Crane's two reference-rewriting
hooks are disabled for the app so future embedded signed helper bytes stay intact.

Final independent source review found no unresolved blocker and confirmed the
Windows reports; it explicitly leaves A0 open for Mac output proof.

Finish Mac native output before closing A0. Then freeze
A1 interfaces and proceed to authenticated loading, shared video/audio ownership,
location actions, per-item galleries and the separate live-account acceptance
matrix. CI remains disabled; the user's installed Ode was not replaced, and no
commit or push was performed.
