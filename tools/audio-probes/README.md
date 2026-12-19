# Audio output proof probe

This test-only executable captures a selected **output endpoint** on Windows
(WASAPI loopback) or macOS (CoreAudio process tap). It never selects a default
input device. On macOS it refuses duplex endpoints because CPAL would use their
input instead of creating a process tap. Ode and `ode-audio` do not depend on it.

```sh
CARGO_TARGET_DIR=target/s7-audio-probes cargo +1.96 build --release --locked --manifest-path tools/audio-probes/Cargo.toml
```

Run inside the isolated VM being tested, with synthetic audio and no personal
apps playing. `--list` inventories output endpoints without starting capture.
Capture defaults to the default output, 10 seconds, 100 ms windows:

```sh
ode-audio-output-probe --duration-ms 10000 --raw capture.f32le --report capture.json
```

The JSONL `ready` event indicates capture is armed. Start the generated tone or
playback scenario after that event. Reports have measured RMS/peak and sample
counts per wall-clock window. A window without callbacks is **unobserved**, not
sampled silence. A successful capture is not itself a passing playback test: a
known positive-control tone and expected play/pause/stop transitions must match.

Raw output is interleaved float32 little-endian at the report's sample rate and
channel count. It contains received samples only; no gaps are silently padded.
Duration is capped at two minutes, raw output at 128 MiB, devices at eight
channels and 192 kHz. The callback uses a fixed 128-packet queue with 4096 samples
per packet; drops/errors invalidate complete capture. Existing files are never
overwritten. Keep captures in ignored `target/s7-live/` and share only synthetic
test audio. Digital endpoint capture establishes delivered samples, not physical
speaker loudness or a claim that a person heard it.

On macOS, the embedded Info.plist names this test and supplies
`NSAudioCaptureUsageDescription`. The first capture can ask for System Audio
Recording permission. Grant it through the VM's normal prompt/settings; do not
reset permissions or silently change routing. This permission belongs to the
capture probe or responsible launcher, and is separate from Ode playback and
notification permissions. A denied tap may produce silence: require the known
positive-control signal before interpreting any silence window. CPAL's private
aggregate/tap is removed when the stream is dropped; no driver is installed.

Linux capture should explicitly use the PipeWire/PulseAudio output monitor, such
as an owned test sink monitor. This executable refuses Linux capture instead of
falling back to a microphone.

Sources: [CPAL 0.18.2 WASAPI behavior](https://docs.rs/crate/cpal/0.18.2/source/src/host/wasapi/mod.rs),
[WASAPI buffer flags](https://learn.microsoft.com/windows/win32/api/audioclient/ne-audioclient-_audclnt_bufferflags),
[CoreAudio loopback](https://docs.rs/crate/cpal/0.18.2/source/src/host/coreaudio/macos/loopback.rs),
and [Apple Core Audio taps](https://developer.apple.com/documentation/CoreAudio/capturing-system-audio-with-core-audio-taps).

For the cross-platform A0 control/capture scenario, use a generated continuous
20-second two-tone fixture with 440 Hz before six seconds and 880 Hz thereafter:

```sh
ode-audio-output-probe --helper /absolute/path/ode-audio --input /absolute/path/tone.wav --duration-ms 30000 --raw scenario.f32le --report scenario.json
```

The probe owns the helper's pipes, checks ready/play/pause/seek-to-8000/mute/
unmute/end/restart/stop and a second child exiting on stdin EOF. After unmuting,
it seeks to 19 seconds, waits for the ended state within four seconds, then proves
that Play restarts from zero with captured 440 Hz output. It captures initial paused,
playing, paused, post-seek playing, muted, unmuted and post-stop phases, ignoring
250 ms after each transition and 100 ms before its end. Helper events and phase
bounds share the capture clock; sample-backed position checks and two-second exit
checks are recorded separately from PCM checks. Playing phases also require at
least 60% measured energy at 440 Hz before seek and 880 Hz after seek; an unrelated
tone cannot pass merely because the helper reports a new position. The scenario ends capture early
when complete; the duration argument is its maximum capture budget. A phase with
fewer than two observed windows is incomplete, including a silent WASAPI endpoint
which stops delivering callbacks. No missing packets are counted as silence.

On Windows, the probe starts an owned zero-valued output stream on the selected
endpoint before capture and keeps it active through the post-stop phase. This
keeps the WASAPI mixer clocked after the helper exits so loopback can deliver
measured silence. Zeros mixed into an output cannot hide a sounding helper; the
capture queue still contains received native mixer samples only. Reports declare
`keepalive_output` and its purpose explicitly. Keepalive errors invalidate the
capture alongside capture-stream errors, and the stream is destroyed after capture.
`stream_error_records` preserve each native error's source (`capture` or
`keepalive_output`), typed CPAL kind, message, elapsed milliseconds after the
measurement clock armed, elapsed setup time and whether the first actual capture
packet had arrived. Prearm errors are retained separately in `startup_errors`.

Windows capture and the silent output clock run for a bounded 1000 ms warmup
before arming measurement. Warmup PCM is discarded, and the helper cannot start
before measurement is armed. At least one nonempty capture packet must arrive
during warmup; otherwise the report fails and the helper is not started.

The first WASAPI GetBuffer discontinuity flag can be undefined. The probe accepts
at most one **capture Xrun before both arming and the first nonempty input
callback** as this startup condition. Its full error record remains in the
report, with `startup_xrun_accepted` and the exact `startup_error_policy`.
There is no guessed millisecond cutoff. A repeated Xrun, one after the first
packet, a keepalive fault, any other startup error, or **any error after arming**
fails the report. The scenario and its tone/silence proofs exclude warmup;
this rule cannot exempt a glitch overlapping fixture playback.

The Windows test probe requests a capture ring of approximately 100 ms
(`sample_rate / 10` frames) instead of WASAPI's minimum default ring, allowing
headroom for VM scheduling jitter. This changes capture buffering, not the
native callback period or the playback helper. The request is recorded as
`requested_capture_buffer_frames` and `requested_capture_buffer_ms`; it is not a
claim that the device granted an exact size. Other platforms and the silent
render clock keep their existing defaults. The 250 ms transition margin exceeds
this requested buffering. Every armed XRUN still fails the run.

Cleanup polls the exact owned child for at most two seconds after attempting kill;
kill/reap failures are recorded as failed evidence. The capture thread waits at
most five seconds for cancelled control work to return through its completion
channel; it never performs an unbounded thread join. The outer VM command still
needs a deadline for native capture-device setup/destruction faults.
