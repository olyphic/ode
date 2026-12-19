# Ode audio helper

This is the separately built S7 decoder/output process used by the Matrix client.
FFmpeg decodes an owned local file; CPAL opens only the default
output device. The helper never receives account credentials, media URLs, keys or
network clients. No input device or microphone permission is used.

Build the verified target FFmpeg audio prefix using the existing native installer,
then build this standalone package with that prefix:

```sh
cargo run -p ode-opentui-setup --locked -- --audio-native
ODE_AUDIO_FFMPEG_DIR="$PWD/.opentui/audio-native/aarch64-apple-darwin" \
  CARGO_TARGET_DIR="$PWD/target/s7-audio" \
  cargo build --manifest-path tools/ode-audio/Cargo.toml --locked
```

Use the actual target prefix for Linux or Windows. The build consumes local
headers/static archives; it never downloads FFmpeg, invokes another Cargo build,
or discovers an arbitrary executable through PATH. Cargo.lock pins CPAL 0.18.2.
Decoder support is intentionally limited to Ogg/Opus, MP3 and WAV with PCM s16le,
s24le, s32le or f32le. Other containers/codecs return a truthful error. The native
prefix manifest and license/source notices belong with the distributed helper.

## Protocol 1

Launch with `--input ABSOLUTE_UTF8_PATH --generation UNSIGNED_NUMBER` and own its
stdin/stdout pipes. The helper initializes paused. Only explicit Play starts
content. A `ready` event includes duration (milliseconds or null), sample rate
48000 and two channels. Send one JSON object per newline:

```json
{"op":"play"}
{"op":"pause"}
{"op":"seek","position_ms":1000}
{"op":"mute","muted":true}
{"op":"stop"}
```

Every event carries `generation`. Events are `ready`, `state`, `progress`, `error`
or `probe`. State names are `playing`, `paused`, `ended`, `stopped`; state events
include `position_ms`. Progress emits at most four times per second and includes
`position_ms`, `consumed_frames`, `buffered_frames`, `underflows`, `output_xruns`.
The last counter records recoverable device-buffer underruns/overruns. CPAL route
change and real-time scheduling notices also keep the stream alive; device loss,
stream invalidation and other errors remain fatal. Consumed frames
are actual media frames taken by the output callback; silence on underflow and
logical pause do not advance position. Mute still consumes content. Seek resets
the consumed count and publishes a new ring epoch, retiring queued old PCM.
Ended includes `duration_ms` corrected from observed consumed media position.
Container duration is a hint: seek admission uses the thirty-minute bound and
the native decoder's validated actual seek result, rather than rejecting solely
because metadata claims a shorter duration. An unsupported native seek fails
truthfully; a successful seek reports its actual decoded origin.

Stop exits the process. EOF on stdin exits immediately from an independent
watchdog, including when decoder/device startup or destruction is blocked. The
supervisor must still retain exact process ownership, impose the startup/stop
deadlines, kill/reap on timeout, and retain the private input through reap. A
launcher return is not proof of teardown. An output failure or invalid/full
control queue fails instead of inventing progress. A malformed/oversized control
frame or full queue exits with status 1 directly from the reader; it does not
wait for the possibly blocked native thread or attempt a potentially blocking
diagnostic write. The supervisor reports unexpected exit as a playback failure.

`--lease PATH` opens and holds a shared workspace lease independently from the
parent. The parent's lease must also be shared; janitor admission requires an
exclusive lock. Existing video's exclusive parent lease needs adapting before
app integration. A0 fixture/probe commands can omit the lease. Production launch
must supply it after private directory/ACL and descriptor validation. No credential
handles should be inherited. IPC EOF remains necessary for parent-crash silence;
the OS closes the child lease on exit and only then may abandoned cleanup succeed.

`--probe` decodes all frames without creating an output stream and reports
`decoded_frames`, `nonzero_samples`, `peak`, `duration_ms`. It does not monitor
stdin EOF, so it works under noninteractive VM execution. This is decoder proof,
not audible-output proof. `--version` reports the protocol and selected backend.

## Bounds and remaining gates

- Encoded file is nonempty and at most 32 MiB. Decoded duration/work is at most
  thirty minutes per explicit seek, independently of sender timestamps.
- Inputs: one selected supported audio stream, at most eight channels, 8–192 kHz;
  changing format is rejected. Decoded input frames are at most 16384 samples;
  encoded packets at most 1 MiB; resampled frames at most 131072 stereo frames.
- Native AVIO buffer is 32 KiB; probing examines at most 1 MiB with five seconds
  of format analysis metadata and at most eight streams. External/nested
  protocols and other demuxers are disabled. AVIO reads only the opened file.
- `av_max_alloc` limits each native allocation to 64 MiB, **not total memory**.
  Native parser/decoder bookkeeping can allocate before application validation.
  Parent deadline/process containment and hostile-input peak-memory measurement
  remain acceptance requirements; do not claim an overall memory cap.
- Fixed output is 48 kHz stereo float32 internally. The lock-free SPSC ring holds
  65536 frames (524288 PCM bytes), below the two-second budget. One fixed converted
  native frame uses at most 1048576 bytes; the Rust decode chunk is 32768 bytes.
- Callback has no allocations, blocking locks, file access or decoder calls. It
  copies/clamps/converts samples and updates atomics. Float32, signed16 and
  unsigned16 device formats are supported when the device offers 48 kHz stereo;
  otherwise startup fails explicitly. Device negotiation beyond that is deferred.
- Control frames are at most 16 KiB and eight queued commands. A malformed frame
  or overflow terminates with error; a supervisor can coalesce seeks before IPC.

Run `cargo test --manifest-path tools/ode-audio/Cargo.toml --locked` with the native
prefix configured. Unix integration tests use a real FIFO to prove EOF and
exact-child cancellation while native `fopen` is blocked, exercise UTF-8 paths,
and reject corrupt/oversized/hostile inputs without using a personal output
device. Portable native-contract tests exercise the actual checked C timestamp
arithmetic at integer/rescaling boundaries and decode real generated Opus silence
packets through EOF and restart. Dishonest one-second Ogg granules and unknown
duration in unfinished Ogg streams cannot bypass the thirty-minute actual decoded
work ceiling. These fixtures are generated in the test and require no encoder or
network. Native stop/decode-driver stalls, Windows job ownership, Windows ACLs,
output capture, final packaging/signing and all real-VM scenarios remain separate
acceptance gates. Unit/probe results do not establish them.
