---
kind: implementation-results
status: complete
---

# S7 live audio playback and resume

December 11–12, 2026. This records the received-audio subset of the
[S7 plan](../../planning/message-presentation-s7.md), not complete S7 acceptance.
The user selected inline playback with an optional expanded player, plus
per-account in-memory resume positions when switching clips.

## Artifacts and corpus

The native builds used source archive SHA-256
`5e10c93b9d3eca6922940a580adaf6c248d494169773e198a61af02783a1e1d8`.
It includes the current uncommitted integration; version/commit labels alone do
not identify these binaries. Ignored evidence lives under
`target/s7-live/integration/`, including the source manifest and exact commands.

| Platform / terminal | App SHA-256 |
| --- | --- |
| macOS 26.6.2 ARM64 / Apple Terminal | `ef3df3d0632a7ee274e4f36bdc6e070479d4e505cc3018c2fc8c61c1c910be9e` |
| Windows 11 26H2 ARM64 / Windows Terminal | `00a0c836fbc71bbba0d0b7b38f55bd3ee52955d0c5bb40c00bcb4aad0c67e418` |
| Ubuntu 26.04.1 ARM64 / GNOME Terminal | `0729c6f94bc9740539cbdb27063a2abd42adbc3a5a688bf298ad994370fc970e` |

Two dedicated test accounts exchanged six real encrypted `m.audio` events using
the pinned Matrix SDK: WAV, Opus voice and MP3 in both directions. Cross-account
decryption and authenticated media downloads matched the uploaded plaintext
hashes. The voice events contain 200 waveform bins derived from generated PCM.
Only the helper sessions created for this corpus were logged out; no credentials
or sessions were written to evidence. The corpus used synthetic tones, not a
microphone or personal recordings.

Clip A changes from 440 to 880 Hz at six seconds; clip B changes from 660 to
1320 Hz. That lets a measured resumed 880 Hz signal distinguish A's saved position
from an accidental restart at zero.

## Measured results

All three native apps played received encrypted WAV, Opus voice and MP3. GUI and
speaker-output measurements verified switching clips, independently retained
positions, explicit resume, Pause silence, completed clips restarting at zero,
no automatic return to another paused clip, Expand/Collapse preserving playback,
and explicit Stop resetting the position and reaping the owned helper.

| Platform | Output evidence |
| --- | --- |
| macOS | CoreAudio process tap of an output-only device. B resumed with 1320 Hz; A resumed with 880 Hz. Sampled Pause and end silence; MP3 continued after Collapse. The accepted 120-second capture completed with zero stream errors or dropped packets. One helper while playing, zero after Stop. |
| Ubuntu | Explicit PipeWire `Audio/Sink` monitor. A resumed with 880 Hz and B with its own tone; no other tone family overlapped. Fresh measurements proved MP3 playback, Pause silence, post-Collapse output and Stop silence. One helper while playing, zero after Stop. |
| Windows | WASAPI speaker-output loopback. Controlled output was 880 → 660 → 880 → silence with independent saved positions. Expand/Collapse retained the same helper PID. The accepted 20-second capture completed with zero runtime errors or dropped packets using an isolated 500 ms recorder buffer. |

The Windows recorder initially used a 100 ms capture ring and reported runtime
XRUNs. Those reports and raw data remain preserved as incomplete captures.
One bounded diagnostic changed only an ignored copy of the test recorder to a
500 ms ring; its error policy stayed unchanged and the production app/helper
were not modified. It captured the controlled switch cleanly. This is consistent
with recorder-buffer or scheduling sensitivity in the VM; no Ode playback fault
was observed. The previously declared single pre-arm Windows startup discontinuity
policy remains explicit in the reports.

Exploratory measurements taken after a recorder timed out contain zero frames
and are not silence proofs. Some exploratory clips finished before a manual
action; those are not resume proofs. Accepted phases are named and asserted in
the platform reports, with the unsuccessful attempts retained.

## Startup fix and final verification

A separate Windows startup issue was discovered: queued terminal device/palette
reply fragments appeared in the composer after account restore. Nothing was
submitted. Deferring Ode's Windows colour queries until the persistent Host owns
input reduced the issue but did not fully resolve it. The final fix drains already
ready input before rendering, bounded to 32 reads and 128 KiB, using one poll
timestamp. It preserves a full read buffer for the Windows decoder. It adds no
text filtering or draft clearing and changes no native parser ABI.

A fresh Windows process now restores an empty composer, loads all 16 palette
entries plus foreground/background/cursor, and preserves literal protocol-looking
typed text. Audio Play/Pause/Stop also passed. Truly delayed OSC fragments beyond
the queued-input case remain a native parser limitation.

The final production delta archive is
`5e598092ab144faaa3afc3db3f3841ff2d5a1a490c0afe8f891edf2fc45562d1`;
earlier partial-fix evidence is retained. Final native artifact hashes and smoke
results are in `target/s7-live/integration/matrix.json`. The audio engine and helper
did not change after the speaker-output captures; final builds repeat fresh-process
audio smoke checks. All three finish with playback stopped and zero helpers.

| Final app | SHA-256 |
| --- | --- |
| macOS | `98e2b27393d3dbdfea921b907bd14686f88dac8955e55f6f2fd41529015fb696` |
| Windows | `3f688fdcb6b6ad076577a0a09094c2589bb68b938134de28582f4eef3fdf8fa1` |
| Ubuntu | `efcd31cc858d27a7b3e581cdb1cecf3b5ceed736fafe70fce163f5a477ddaa4b` |

Final local checks: 1,251 tests passed, six ignored, zero failures; strict all-target
Clippy and debug build passed. Vendored startup tests, all eight Host tests and
canonical vendor reproduction passed. One earlier broad test attempt encountered
a transient inherited file-lock contention while preparing a test fixture; a shared
bounded test-only lock retry resolved it without changing production cleanup policy
or assertions. The failed run is retained as `final-tests-attempt1.log`.

## Remaining work

The Mac VM is now unlocked and its native output proof is present. Broader S7
location/gallery/export, failure and account-transition acceptance, final package
checks and release artifacts remain separate gates. These ARM64 VM results do
not establish x86_64, KDE, alternate terminals or older macOS support.

Microphone recording and voice-message sending remain on the follow-up roadmap;
they were not implemented or exercised here. Playback was left stopped on every
VM, with no audio helper remaining. Persistent settings and sound volumes were
not changed for the audio tests.
